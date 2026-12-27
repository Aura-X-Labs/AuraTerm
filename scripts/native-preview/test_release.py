import json
from pathlib import Path
import subprocess
import tempfile
import tomllib
import unittest

from gate import blockers
from release import CHANNEL, ROOT, VERSION, digest, keypair, public, run, target, verify, version


class PolicyTests(unittest.TestCase):
    def test_services_report_the_preview_version(self):
        # Cloud enrollment and assistance send the service crate's package version.
        with (ROOT / "native/services/Cargo.toml").open("rb") as manifest:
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
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            out = root / "out"
            out.mkdir()
            key = keypair(root)
            trusted = root / "public.pem"
            public(key, trusted)
            suffix = {"linux-x64": ".deb","windows-x64": ".exe","macos-arm64": ".dmg"}[target()]
            base = f"AuraTerm-NativePreview-{VERSION}-{target()}-internal"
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
            for invalid in [dict(channel="stable"),dict(platform="other"),dict(files={"../evil":"0"})]:
                sign(**invalid)
                with self.assertRaises(ValueError):
                    verify(out,trusted,internal=True)
            sign()
            (out / names[0]).write_bytes(b"changed")
            with self.assertRaises(ValueError):
                verify(out,trusted,internal=True)
