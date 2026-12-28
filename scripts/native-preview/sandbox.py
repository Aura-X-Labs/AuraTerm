"""CI-only macOS sandbox probe. Never produce an App Store submission."""
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile

from packages import ROOT, run, output, target


def main():
    if target() != "macos-arm64":
        raise SystemExit("macOS arm64 required")
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        bundle = tmp / "AuraTermSandboxProbe.app"
        contents = bundle / "Contents"
        executable = contents / "MacOS/auraterm-native"
        executable.parent.mkdir(parents=True)
        shutil.copy2(ROOT / "native/target/release/auraterm-native", executable)
        metadata = dict(CFBundleIdentifier="com.auraterm.native.sandboxprobe",
                        CFBundleExecutable=executable.name, CFBundleVersion="1",
                        CFBundleName="AuraTermSandboxProbe", CFBundlePackageType="APPL")
        (contents / "Info.plist").write_bytes(plistlib.dumps(metadata))
        entitlements = tmp / "sandbox.plist"
        entitlements.write_bytes(plistlib.dumps({"com.apple.security.app-sandbox": True}))
        run("codesign", "--force", "--sign", "-", "--entitlements", entitlements, bundle)
        run("codesign", "--verify", "--strict", bundle)
        actual = run("codesign", "-d", "--entitlements", "-", "--xml", bundle, stdout=subprocess.PIPE)
        if plistlib.loads(actual.stdout).get("com.apple.security.app-sandbox") is not True:
            raise RuntimeError("Sandbox entitlement missing")
        if "local=blocked" not in output(executable, "--store-policy-check"):
            raise RuntimeError("Local adapter was not blocked")
        for flag in ["--p1", "--window-smoke", "--p2-smoke", "--p3-smoke"]:
            process = subprocess.run([executable, flag], capture_output=True, timeout=20)
            if process.returncode == 0 or b"Local shells are disabled" not in process.stderr:
                raise RuntimeError("Missing local-shell denial for " + flag)
        print("Sandbox signing and local-shell denials passed")


if __name__ == "__main__":
    main()
