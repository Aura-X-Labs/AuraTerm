#!/usr/bin/env python3
"""Check the locked frontend before starting Tauri, even on a fresh checkout."""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path


def check_tools():
    print(f"Python {sys.version.split()[0]}")
    ok = True
    for tool in ("node", "npm", "rustc", "cargo"):
        try:
            result = subprocess.run(
                [shutil.which(tool) or tool, "--version"],
                check=True, capture_output=True, text=True,
            )
            version = result.stdout.strip()
            print(version if version.startswith(tool) else f"{tool} {version}")
        except (OSError, subprocess.CalledProcessError) as error:
            print(f"Cannot run {tool} --version: {error}", file=sys.stderr)
            ok = False
    return ok


def read_object(path):
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except ValueError as error:
        raise ValueError(f"Invalid JSON in {path}: {error}") from error
    if not isinstance(data, dict):
        raise ValueError(f"Expected a JSON object in {path}")
    return data


def read_lock(root):
    manifest = read_object(root / "package.json")
    data = (root / "package-lock.json").read_bytes()
    try:
        packages = json.loads(data)["packages"]
    except (KeyError, TypeError, ValueError) as error:
        raise ValueError("Invalid package-lock.json") from error
    if not isinstance(packages, dict) or not isinstance(packages.get(""), dict):
        raise ValueError("Missing root package in package-lock.json")
    for group in ("dependencies", "devDependencies"):
        required = manifest.get(group, {})
        if required != packages[""].get(group, {}):
            raise ValueError(
                f"{group} differ between package.json and package-lock.json. "
                "Restore matching files before installing."
            )
        for name in required:
            if not packages.get(f"node_modules/{name}", {}).get("version"):
                raise ValueError(f"Missing {name} in package-lock.json")
    return packages, hashlib.sha256(data).hexdigest()


def tree_problem(root, packages):
    modules = root / "node_modules"
    if not modules.is_dir():
        return "node_modules is missing"

    # npm records which optional packages were actually installed on this OS.
    # This also lets us reuse a clean npm ci made outside the Makefile.
    hidden = modules / ".package-lock.json"
    try:
        installed = read_object(hidden).get("packages")
    except (OSError, ValueError):
        installed = None
    if not isinstance(installed, dict):
        return "npm's node_modules/.package-lock.json is missing or invalid"

    # These tools publish their native bindings as mutually exclusive optional
    # packages. An install with --omit=optional leaves the JS wrappers unusable.
    for tool in ("@tauri-apps/cli", "rolldown", "lightningcss"):
        variants = packages.get(f"node_modules/{tool}", {}).get("optionalDependencies", {})
        if variants and not any(f"node_modules/{name}" in installed for name in variants):
            return f"Missing native binding for {tool}"

    for path, spec in packages.items():
        if not path or (spec.get("optional") and path not in installed):
            continue
        entry = installed.get(path)
        if not isinstance(entry, dict) or any(
            entry.get(key) != spec.get(key) for key in ("version", "integrity")
        ):
            return f"{path} does not match package-lock.json"
        try:
            actual = read_object(root / path / "package.json")
        except (OSError, ValueError):
            return f"{path}/package.json is missing or invalid"
        if actual.get("version") != spec["version"]:
            return f"{path} needs version {spec['version']}, found {actual.get('version')}"
    for name in packages[""].get("devDependencies", {}):
        for command in packages[f"node_modules/{name}"].get("bin", {}):
            executable = command + (".cmd" if os.name == "nt" else "")
            if not (modules / ".bin" / executable).is_file():
                return f"Missing executable for {command}"
    return None


def npm_ci(root):
    # On Windows npm is a .cmd shim. Resolve it before calling CreateProcess.
    subprocess.run(
        [shutil.which("npm") or "npm", "ci", "--include=dev", "--include=optional",
         "--prefer-offline", "--no-audit", "--no-fund"],
        cwd=root, check=True,
    )


def main(action, root):
    tools_ok = action != "diag" or check_tools()
    stamp = root / "node_modules" / ".auraterm-lock.sha256"
    try:
        packages, digest = read_lock(root)
        problem = None
        if action != "install":
            if stamp.exists() and stamp.read_bytes().strip() != digest.encode():
                problem = "package-lock.json changed"
            else:
                problem = tree_problem(root, packages)
        if action == "diag":
            if problem:
                print(f"{problem}. Run make install to repair.", file=sys.stderr)
            else:
                print("Frontend dependencies match package-lock.json.")
            return int(bool(problem) or not tools_ok)

        if action == "install" or problem:
            if problem:
                print(f"Frontend check: {problem}.")
            print("Installing locked frontend dependencies with npm ci...", flush=True)
            stamp.unlink(missing_ok=True)
            npm_ci(root)
            problem = tree_problem(root, packages)
            if problem:
                print(f"Frontend check failed after npm ci: {problem}", file=sys.stderr)
                return 1
        if not stamp.exists():
            stamp.write_text(digest + "\n", encoding="ascii")
        return 0
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(f"Frontend dependency check failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("ensure", "install", "diag"))
    sys.exit(main(parser.parse_args().action, Path(__file__).resolve().parents[1]))
