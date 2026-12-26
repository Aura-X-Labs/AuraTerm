#!/usr/bin/env python3
"""Exercise frontend dependency checks in a temporary checkout without npm."""

import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))

import frontend_deps  # noqa: E402


def write_json(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data), encoding="utf-8")


def install_tree(root, *, optional=()):
    lock = json.loads((root / "package-lock.json").read_text(encoding="utf-8"))
    installed = {}
    for path, spec in lock["packages"].items():
        if not path or (spec.get("optional") and path not in optional):
            continue
        installed[path] = spec
        write_json(root / path / "package.json",
                   {"name": path.split("/", 1)[1], "version": spec["version"]})
    modules = root / "node_modules"
    write_json(modules / ".package-lock.json", {"lockfileVersion": 3, "packages": installed})
    (modules / ".bin").mkdir(exist_ok=True)
    (modules / ".bin" / ("vite.cmd" if os.name == "nt" else "vite")).touch()


class FrontendDepsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.modules = self.root / "node_modules"
        manifest = {"name": "auraterm", "version": "1.0.0",
                    "dependencies": {"vue": "^3.5.0", "@xterm/xterm": "^6.0.0"},
                    "devDependencies": {"vite": "^8.0.0"}}
        self.lock = {"lockfileVersion": 3, "packages": {
            "": manifest,
            "node_modules/vue": {"version": "3.5.41"},
            "node_modules/@xterm/xterm": {"version": "6.0.0"},
            "node_modules/vite": {"version": "8.2.2", "dev": True, "bin": {"vite": "bin/vite.js"}},
            "node_modules/fsevents": {"version": "2.3.3", "optional": True},
        }}
        write_json(self.root / "package.json", manifest)
        write_json(self.root / "package-lock.json", self.lock)
        ci = patch.object(frontend_deps, "npm_ci", side_effect=install_tree)
        self.ci = ci.start()
        self.addCleanup(ci.stop)

    def run_main(self, action="ensure"):
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            return frontend_deps.main(action, self.root)

    def assert_installs_once(self):
        self.assertEqual(self.run_main(), 0)
        self.assertEqual(self.run_main(), 0)
        self.ci.assert_called_once_with(self.root)

    def test_reuses_an_existing_npm_ci_even_without_a_stamp(self):
        install_tree(self.root)
        self.assertEqual(self.run_main(), 0)
        self.assertEqual(self.run_main(), 0)
        self.ci.assert_not_called()

    def test_fresh_checkout_installs_once(self):
        self.assert_installs_once()

    def test_repairs_omitted_native_bindings_without_requiring_every_platform(self):
        packages = self.lock["packages"]
        packages["node_modules/rolldown"] = {
            "version": "1.2.5",
            "optionalDependencies": {"binding-a": "1.2.5", "binding-b": "1.2.5"},
        }
        for name in ("binding-a", "binding-b"):
            packages[f"node_modules/{name}"] = {"version": "1.2.5", "optional": True}
        write_json(self.root / "package-lock.json", self.lock)
        install_tree(self.root)
        self.ci.side_effect = lambda root: install_tree(root, optional=("node_modules/binding-a",))
        self.assert_installs_once()

    def test_wrong_version_inside_the_declared_range_is_repaired(self):
        install_tree(self.root)
        self.assertEqual(self.run_main(), 0)
        write_json(self.modules / "vue/package.json", {"name": "vue", "version": "3.5.40"})
        self.assert_installs_once()

    def test_repairs_missing_scoped_package_dev_dependency_or_executable(self):
        install_tree(self.root)
        for path in ("@xterm/xterm/package.json", "vite/package.json",
                     ".bin/vite.cmd" if os.name == "nt" else ".bin/vite"):
            with self.subTest(path=path):
                self.ci.reset_mock()
                (self.modules / path).unlink()
                self.assert_installs_once()

    def test_lock_change_reinstalls_even_when_versions_are_unchanged(self):
        install_tree(self.root)
        self.assertEqual(self.run_main(), 0)
        self.lock["packages"]["node_modules/vue"]["license"] = "MIT"
        write_json(self.root / "package-lock.json", self.lock)
        self.assert_installs_once()

    def test_explicit_install_always_runs_ci(self):
        install_tree(self.root)
        self.assertEqual(self.run_main("install"), 0)
        self.ci.assert_called_once_with(self.root)

    def test_inconsistent_manifests_stop_before_install(self):
        install_tree(self.root)
        self.lock["packages"][""]["dependencies"]["vue"] = "^3.4.0"
        write_json(self.root / "package-lock.json", self.lock)
        self.assertNotEqual(self.run_main(), 0)
        self.ci.assert_not_called()

    def test_repairs_inconsistent_npm_metadata_without_a_stamp(self):
        install_tree(self.root)
        self.lock["packages"]["node_modules/vue"]["integrity"] = "changed"
        write_json(self.root / "package-lock.json", self.lock)
        self.assert_installs_once()

    def test_failed_ci_blocks_startup(self):
        self.ci.side_effect = subprocess.CalledProcessError(1, ["npm", "ci"])
        self.assertNotEqual(self.run_main(), 0)
        self.ci.assert_called_once_with(self.root)

    def test_incomplete_install_blocks_startup(self):
        def partial_install(root):
            install_tree(root)
            (root / "node_modules/vite/package.json").unlink()

        self.ci.side_effect = partial_install
        self.assertNotEqual(self.run_main(), 0)
        self.ci.assert_called_once_with(self.root)

    @patch.object(frontend_deps, "check_tools", return_value=True)
    def test_diag_only_reports_problems(self, tools):
        def snapshot():
            return {p: p.read_bytes() for p in self.root.rglob("*") if p.is_file()}

        before = snapshot()
        self.assertNotEqual(self.run_main("diag"), 0)
        self.assertEqual(snapshot(), before)
        install_tree(self.root)
        before = snapshot()
        self.assertEqual(self.run_main("diag"), 0)
        self.assertEqual(snapshot(), before)
        tools.return_value = False
        self.assertNotEqual(self.run_main("diag"), 0)
        tools.return_value = True
        (self.modules / ".package-lock.json").write_text("{", encoding="utf-8")
        before = snapshot()
        self.assertNotEqual(self.run_main("diag"), 0)
        self.assertEqual(snapshot(), before)
        self.ci.assert_not_called()
        tools.assert_called()


if __name__ == "__main__":
    unittest.main()
