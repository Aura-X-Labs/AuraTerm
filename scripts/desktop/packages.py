"""Per-platform package builders. Never upload, enroll a certificate, or edit a stable installation."""
import hashlib
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
ICONS = ROOT / "native/icons"
LICENSE = ROOT / "LICENSE"
APP = "AuraTerm"
NAME = "auraterm"
IDENTITY = "com.auraxlab.auraterm"
TEST_SUBJECT = "CN=AuraTerm Local Test Only"


def run(*args, **kwargs):
    return subprocess.run([str(a) for a in args], check=True, timeout=kwargs.pop("timeout", 180),
                          **kwargs)


def output(*args):
    return run(*args, stdout=subprocess.PIPE, text=True).stdout.strip()


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def target():
    pair = (platform.system(), platform.machine().lower())
    return {("Windows", "amd64"): "windows-x64", ("Linux", "x86_64"): "linux-x64",
            ("Darwin", "arm64"): "macos-arm64"}[pair]


def sdk(tool):
    root = Path(os.environ["ProgramFiles(x86)"]) / "Windows Kits/10/bin"
    return max(root.glob("10.*/x64/" + tool + ".exe"),
               key=lambda p: tuple(map(int, p.parents[1].name.split("."))))


def iscc():
    return shutil.which("ISCC.exe") or Path(os.environ["ProgramFiles(x86)"]) / "Inno Setup 6/ISCC.exe"


def windows(binary, version, out, base, work, test_key):
    sdk_sign = sdk("signtool")
    source = work / "package"
    source.mkdir()
    app = source / "auraterm.exe"
    shutil.copyfile(binary, app)
    marker = source / "auraterm.version"
    marker.write_text(version, encoding="ascii")
    shutil.copyfile(LICENSE, source / "LICENSE")
    if test_key:
        subject = TEST_SUBJECT
        cert, pfx = work / "local.crt", work / "local.pfx"
        config = work / "test.cnf"
        config.write_text("[req]\ndistinguished_name=subject\n[subject]\n")
        run("openssl", "req", "-config", config, "-new", "-x509", "-key", test_key, "-days", "2",
            "-subj", "/" + subject, "-addext", "extendedKeyUsage=codeSigning",
            "-addext", "keyUsage=digitalSignature", "-out", cert)
        run("openssl", "pkcs12", "-export", "-inkey", test_key, "-in", cert,
            "-keysig", "-CSP", "Microsoft Enhanced RSA and AES Cryptographic Provider",
            "-out", pfx, "-passout", "pass:")
        signing = [sdk_sign, "sign", "/fd", "SHA256", "/f", pfx]
    else:
        thumb = os.environ["AURATERM_CERT_SHA1"]
        if not re.fullmatch("[0-9A-Fa-f]{40}", thumb):
            raise ValueError("Expected certificate thumbprint in CurrentUser/My")
        subject = output("powershell.exe", "-NoProfile", "-Command",
                         "(Get-Item Cert:\\CurrentUser\\My\\" + thumb + ").Subject")
        timestamp = os.environ["AURATERM_TIMESTAMP_URL"]
        if not re.fullmatch(r"https://[\w./:-]+", timestamp) or not subject:
            raise ValueError("Provide a certificate and HTTPS timestamp service")
        signing = [sdk_sign, "sign", "/fd", "SHA256", "/sha1", thumb,
                   "/tr", timestamp, "/td", "SHA256"]
    run(*signing, app)
    setup = out / (base + ".exe")
    compiler = [iscc(), "/Q", "/DVersion=" + version, "/DOutput=" + str(out),
                "/DBase=" + base, "/DIcon=" + str(ICONS / "icon.ico"),
                "/DBinary=" + str(app), "/DMarker=" + str(marker), "/DLicensePath=" + str(LICENSE)]
    if not test_key:
        compiler += ["/DSignRelease", "/Sauraterm=" + subprocess.list2cmdline(list(map(str, signing))) + " $f"]
    run(*compiler, HERE / "auraterm.iss")
    if test_key:
        run(*signing, setup)
    msix = out / (base + ".msix")
    run("powershell.exe", "-NoProfile", "-ExecutionPolicy", "RemoteSigned", "-File", HERE / "msix.ps1", "-Root", source,
        "-Icon", ICONS / "icon.png", "-Version", version, "-Publisher", subject)
    run(sdk("makeappx"), "pack", "/d", source, "/p", msix, "/o", stdout=subprocess.DEVNULL)
    run(*signing, msix)
    expanded = work / "expanded"
    run(sdk("makeappx"), "unpack", "/p", msix, "/d", expanded, stdout=subprocess.DEVNULL)
    if digest(expanded / app.name) != digest(app):
        raise ValueError("MSIX payload mismatch")
    for path in [app, setup, msix]:
        if test_key:
            # The temporary signer is deliberately outside the system trust store.
            finger = output("openssl", "x509", "-in", cert, "-noout", "-fingerprint", "-sha1")
            expected = finger.split("=")[-1].replace(":", "").upper()
            result = run("powershell.exe", "-NoProfile", "-Command",
                         "(Get-AuthenticodeSignature -LiteralPath $env:AURATERM_FILE).SignerCertificate.Thumbprint",
                         env={**os.environ, "AURATERM_FILE": str(path)}, text=True, stdout=subprocess.PIPE)
            if result.stdout.strip().upper() != expected:
                raise ValueError("Unexpected local signer for " + path.name)
        else:
            run(sdk_sign, "verify", "/pa", "/all", "/v", path)
    return setup, [msix], digest(app)


def linux(binary, version, out, base, work):
    tree = work / "package"
    app = tree / "usr/bin" / NAME
    app.parent.mkdir(parents=True)
    shutil.copyfile(binary, app)
    app.chmod(0o755)
    info = tree / "DEBIAN"
    info.mkdir()
    (info / "control").write_text(f"""Package: {NAME}
Version: {version}
Architecture: amd64
Section: utils
Priority: optional
Maintainer: Aura X Labs <noreply@auraxlab.com>
Depends: libc6 (>= 2.39), libgcc-s1, libxkbcommon0, libxkbcommon-x11-0, libxcb1, libwayland-client0, libfontconfig1, libvulkan1, libssl3t64, libasound2t64, libzstd1
Description: AuraTerm terminal emulator
""")
    desktop = tree / "usr/share/applications" / (IDENTITY + ".desktop")
    desktop.parent.mkdir(parents=True)
    desktop.write_text(f"""[Desktop Entry]
Type=Application
Name={APP}
Exec=/usr/bin/{NAME}
Icon={IDENTITY}
Terminal=false
Categories=System;TerminalEmulator;
StartupWMClass={IDENTITY}
""")
    for src, rel in [(ICONS / "icon.png", "pixmaps/" + IDENTITY + ".png"),
                     (LICENSE, "doc/" + NAME + "/copyright")]:
        dst = tree / "usr/share" / rel
        dst.parent.mkdir(parents=True)
        shutil.copyfile(src, dst)
    deb = out / (base + ".deb")
    run("dpkg-deb", "--build", "--root-owner-group", "-Zxz", "-z3", tree, deb)
    if output("dpkg-deb", "-f", deb, "Package") != NAME:
        raise ValueError("Invalid Debian package identity")
    return deb, [], digest(app)


def macos_app(binary, version, folder, test):
    if output("lipo", "-archs", binary) != "arm64":
        raise ValueError("Expected native arm64 executable")
    bundle = folder / (APP + ".app")
    contents = bundle / "Contents"
    app = contents / "MacOS/auraterm"
    app.parent.mkdir(parents=True)
    shutil.copy2(binary, app)
    resources = contents / "Resources"
    resources.mkdir()
    shutil.copy2(ICONS / "icon.icns", resources)
    shutil.copy2(LICENSE, resources)
    with (contents / "Info.plist").open("wb") as f:
        plistlib.dump(dict(CFBundleIdentifier=IDENTITY, CFBundleName=APP, CFBundleDisplayName=APP,
                           CFBundleShortVersionString=version, CFBundleVersion=version,
                           CFBundleExecutable=app.name, CFBundlePackageType="APPL",
                           NSHighResolutionCapable=True, CFBundleIconFile="icon.icns",
                           CFBundleLocalizations=["en", "zh_CN"], LSMinimumSystemVersion="13.0"), f)
    identity = "-" if test else os.environ["AURATERM_DEVELOPER_ID"]
    if not test and not identity.startswith("Developer ID Application:"):
        raise ValueError("A Developer ID Application identity is required")
    flags = ["--force", "--sign", identity, "--options", "runtime"]
    if not test:
        flags.append("--timestamp")
    run("codesign", *flags, bundle)
    run("codesign", "--verify", "--strict", "--verbose=2", bundle)
    return bundle, flags


def local_macos(binary, version, out):
    """Never modify a signed app in place. macOS may still be paging in its code."""
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out, prefix=".signing-") as tmp:
        bundle, _ = macos_app(binary, version, Path(tmp), True)
        exe = bundle / "Contents/MacOS/auraterm"
        if not output(exe, "--version").startswith(f"{APP} {version} "):
            raise ValueError("Expected the matching AuraTerm build")
        # Preserve the previous signed bundle as a unit, even when it is running.
        destination = out / bundle.name
        if destination.is_symlink() or (destination.exists() and not destination.is_dir()):
            raise ValueError(f"Unexpected bundle path: {destination}")
        previous = None
        if destination.exists():
            previous = Path(tempfile.mkdtemp(dir=out, prefix=".previous-")) / bundle.name
            destination.rename(previous)
        try:
            return bundle.rename(destination)
        except OSError:
            if previous is not None:
                previous.rename(destination)
            raise


def macos(binary, version, out, base, work, test):
    folder = work / "image"
    bundle, flags = macos_app(binary, version, folder, test)
    app = bundle / "Contents/MacOS/auraterm"
    (folder / "Applications").symlink_to("/Applications")
    dmg = out / (base + ".dmg")
    run("hdiutil", "create", "-srcfolder", folder, "-volname", APP, "-format", "UDZO", dmg)
    run("codesign", *flags, dmg)
    if not test:
        run("xcrun", "notarytool", "submit", dmg, "--keychain-profile",
            os.environ["AURATERM_NOTARY_PROFILE"], "--wait", timeout=1800)
        run("xcrun", "stapler", "staple", dmg)
        run("xcrun", "stapler", "validate", dmg)
        run("spctl", "--assess", "--type", "open", "--context", "context:primary-signature", dmg)
    run("hdiutil", "verify", dmg)
    return dmg, [], digest(app)


def build(binary, version, out, test_key):
    suffix = "-internal" if test_key else ""
    base = f"AuraTerm-{version}-{target()}{suffix}"
    out.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="aura-package-") as tmp:
        work = Path(tmp)
        if target() == "windows-x64":
            return windows(binary, version, out, base, work, test_key)
        if target() == "linux-x64":
            return linux(binary, version, out, base, work)
        return macos(binary, version, out, base, work, bool(test_key))
