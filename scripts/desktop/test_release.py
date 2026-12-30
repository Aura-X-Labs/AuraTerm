import json
import plistlib
from pathlib import Path
import subprocess
import tempfile
import tomllib
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import packages
import portable

from gate import blockers
from release import CHANNEL, ROOT, VERSION, digest, keypair, public, run, target, verify, version


class PolicyTests(unittest.TestCase):
    def test_portable_checks_the_binary_and_preserves_the_zip_layout(self):
        with tempfile.TemporaryDirectory() as td, patch.object(portable, "output") as version_output:
            binary = Path(td) / "auraterm.exe"
            binary.write_bytes(b"binary fixture")
            out = Path(td) / "portable"
            for invalid in ("AuraTerm 0.1.0", f"AuraTerm Native Preview {VERSION}"):
                version_output.return_value = f"{invalid} windows x86_64"
                with self.assertRaises(ValueError):
                    portable.package(binary, out)
                self.assertFalse(out.exists())
            version_output.return_value = f"AuraTerm {VERSION} windows x86_64"
            portable.package(binary, out)
            archive = out / f"AuraTerm-{VERSION}-windows-x64-portable.zip"
            self.assertEqual((out / "SHA256SUMS.txt").read_bytes(),
                             f"{digest(archive)}  {archive.name}\n".encode("ascii"))
            with ZipFile(archive) as z:
                self.assertEqual(set(z.namelist()), {"auraterm-native.exe", "LICENSE", "README.txt"})
                self.assertEqual(z.read("auraterm-native.exe"), binary.read_bytes())
                self.assertEqual(z.read("LICENSE"), packages.LICENSE.read_bytes())
                self.assertIn(f"/tree/v{VERSION}", z.read("README.txt").decode("utf-8-sig"))

    def test_local_build_never_rewrites_an_existing_bundle(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "out"
            binary = Path(td) / "test-binary"

            def fake_output(command, *args):
                return "arm64" if command == "lipo" else f"{packages.APP} {VERSION} macos aarch64"

            with patch.object(packages, "output", side_effect=fake_output), patch.object(packages, "run") as run_mock:
                binary.write_bytes(b"running")
                first = packages.local_macos(binary, VERSION, out)
                exe = first / "Contents/MacOS/auraterm"
                original = exe.stat()
                binary.write_bytes(b"next")
                second = packages.local_macos(binary, VERSION, out)
                self.assertEqual(first, out / "AuraTerm.app")
                self.assertEqual(first, second)
                info = plistlib.loads((second / "Contents/Info.plist").read_bytes())
                self.assertEqual(info["CFBundleDisplayName"], "AuraTerm")
                self.assertEqual(info["CFBundleIdentifier"], "com.auraxlab.auraterm")
                self.assertEqual(info["CFBundleShortVersionString"], VERSION)
                [previous] = out.glob(".previous-*")
                old = previous / first.name / "Contents/MacOS/auraterm"
                self.assertEqual(old.read_bytes(), b"running")
                self.assertEqual(original.st_ino, old.stat().st_ino)
                self.assertEqual(exe.read_bytes(), b"next")
                binary.write_bytes(b"broken")
                run_mock.side_effect = RuntimeError("signing failed")
                with self.assertRaises(RuntimeError):
                    packages.local_macos(binary, VERSION, out)
                self.assertEqual(set(out.iterdir()), {second, previous})
                self.assertEqual(exe.read_bytes(), b"next")

    def test_services_report_the_application_version(self):
        # Cloud enrollment and assistance send the service crate's package version.
        with (ROOT / "crates/services/Cargo.toml").open("rb") as manifest:
            self.assertEqual(tomllib.load(manifest)["package"]["version"], VERSION)

    def test_numeric_versions(self):
        self.assertGreater(version("0.10.0"), version("0.2.0"))
        for bad in ("01.1.1", "../0.1.2", "0.2.0-rc", "0.2", "1.65536.0", None):
            with self.assertRaises(ValueError):
                version(bad)

    def test_no_implicit_promotion(self):
        self.assertIn("p1", blockers("linux-x64", {}, {}))
        self.assertIn("msixInstall", blockers("windows-x64", {}, {}))
        self.assertIn("sandbox", blockers("macos-arm64", {}, {}))
        drill = dict(platform="linux-x64", sequence=["0.1.0", VERSION, "0.1.0"],
                     install=True, upgrade=True, migration=True, rollback=True, smoke=True,
                     signedManifest=True, tamperRejected=True)
        record = dict(version=VERSION, p1=True, p3Online=True, trustedSignature=True,
                      previousStableRetained=True, syncStoppedForRestore=True,
                      userPreviews=["0.1.0",VERSION], openBlockers=[])
        self.assertEqual(blockers("linux-x64", record, drill), [])
        self.assertTrue(blockers("windows-x64", record, drill))
        self.assertTrue(blockers("linux-x64", record, {**drill,"sequence":["0.1.0",VERSION,VERSION]}))
        self.assertTrue(blockers("linux-x64", {**record,"p1":False}, drill))

    def test_signed_manifest_and_tampering(self):
        self.assertEqual(CHANNEL, "stable")
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            out = root / "out"
            out.mkdir()
            key = keypair(root)
            trusted = root / "public.pem"
            public(key, trusted)
            suffix = {"linux-x64": ".deb","windows-x64": ".exe","macos-arm64": ".dmg"}[target()]
            base = f"AuraTerm-{VERSION}-{target()}-internal"
            names = [base + suffix]
            if suffix == ".exe":
                names.append(base + ".msix")
            for name in names:
                (out / name).write_bytes(b"test")
            original = dict(schema=1,channel=CHANNEL,internal=True,platform=target(),version=VERSION,
                            files={n:digest(out / n) for n in names},installer=names[0])
            manifest = out / "release.json"
            def sign(**kwargs):
                manifest.write_text(json.dumps({**original,**kwargs}))
                run("openssl","dgst","-sha256","-sign",key,"-out",out / "release.sig",manifest)
            sign()
            verify(out,trusted,internal=True,installed="0.1.0")
            with self.assertRaises(ValueError):
                verify(out,trusted)
            with self.assertRaises(ValueError):
                verify(out,trusted,internal=True,installed=VERSION)
            with self.assertRaises(ValueError):
                verify(out,out / "untrusted.pem",internal=True)
            manifest.write_text("{}")
            with self.assertRaises(subprocess.CalledProcessError):
                verify(out,trusted,internal=True)
            for invalid in [dict(channel="auraterm-native-preview"),dict(platform="other"),dict(files={"../evil":"0"})]:
                sign(**invalid)
                with self.assertRaises(ValueError):
                    verify(out,trusted,internal=True)
            sign()
            (out / names[0]).write_bytes(b"changed")
            with self.assertRaises(ValueError):
                verify(out,trusted,internal=True)
