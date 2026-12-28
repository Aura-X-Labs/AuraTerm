"""Build and verify offline updates for one native preview platform."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib

from packages import ROOT, build, digest, local_macos, output, run, target

VERSION = tomllib.loads((ROOT / "native/Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
CHANNEL = "auraterm-native-preview"


def version(value):
    if not isinstance(value, str) or not re.fullmatch(r"(0|[1-9]\d{0,4})(\.(0|[1-9]\d{0,4})){2}", value, re.ASCII):
        raise ValueError("Invalid preview version")
    numbers = tuple(map(int, value.split(".")))
    if max(numbers) > 65535:
        raise ValueError("Version component out of range")
    return numbers


def keypair(folder):
    key = folder / "test-key.pem"
    run("openssl", "genrsa", "-out", key, "3072", stderr=subprocess.DEVNULL)
    return key


def public(key, destination):
    run("openssl", "rsa", "-in", key, "-pubout", "-out", destination, stderr=subprocess.DEVNULL)


def sign_release(binary, number, directory, key, test):
    version(number)
    if number == VERSION:
        expected = "AuraTerm Native Preview " + number + " "
        if not output(binary, "--version").startswith(expected):
            raise ValueError("Executable version does not match Cargo")
    elif not test:
        raise ValueError("Historical artifacts are for rehearsals only")
    primary, extras, payload_hash = build(binary, number, directory, key if test else None)
    data = dict(schema=1, channel=CHANNEL, platform=target(), version=number,
                internal=test, installer=primary.name, binarySha256=payload_hash,
                files={p.name: digest(p) for p in [primary, *extras]})
    manifest = directory / "release.json"
    manifest.write_text(json.dumps(data, sort_keys=True, indent=2) + "\n", encoding="utf-8")
    run("openssl", "dgst", "-sha256", "-sign", key, "-out", directory / "release.sig", manifest)


def verify(directory, trust, *, internal=False, installed=None, rollback=False):
    """The caller supplies a trusted key from outside the download."""
    if trust.resolve().is_relative_to(directory.resolve()):
        raise ValueError("Trust key must be supplied independently of the package")
    manifest = directory / "release.json"
    raw = manifest.read_bytes()
    run("openssl", "dgst", "-sha256", "-verify", trust, "-signature",
        directory / "release.sig", input=raw, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    data = json.loads(raw)
    if (data.get("schema") != 1 or data.get("channel") != CHANNEL
            or data.get("internal") is not internal or data.get("platform") != target()):
        raise ValueError("Wrong channel, platform or signing tier")
    candidate = version(data["version"])
    if installed is not None:
        current = version(installed)
        if not (candidate < current if rollback else candidate > current):
            raise ValueError("Unexpected upgrade or rollback direction")
    suffix = {"windows-x64": ".exe", "linux-x64": ".deb", "macos-arm64": ".dmg"}[target()]
    base = f"AuraTerm-NativePreview-{data['version']}-{target()}" + ("-internal" if internal else "")
    expected = {base + suffix}
    if suffix == ".exe":
        expected.add(base + ".msix")
    if set(data["files"]) != expected or data["installer"] != base + suffix:
        raise ValueError("Unexpected artifact names")
    for name, sha in data["files"].items():
        path = directory / name
        if path.is_symlink() or not path.is_file() or digest(path) != sha:
            raise ValueError("Corrupt package " + name)
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    cmds = parser.add_subparsers(dest="action", required=True)
    local = cmds.add_parser("local-macos", help="Ad-hoc sign a new local preview without replacing any existing app.")
    local.add_argument("binary", type=Path)
    local.add_argument("out", type=Path)
    package = cmds.add_parser("package", help="Sign for private preview. No publishing.")
    package.add_argument("binary", type=Path)
    package.add_argument("out", type=Path)
    check = cmds.add_parser("verify")
    check.add_argument("directory", type=Path)
    check.add_argument("--public-key", type=Path, required=True)
    check.add_argument("--installed")
    check.add_argument("--rollback", action="store_true")
    check.add_argument("--internal", action="store_true")
    drill = cmds.add_parser("drill")
    drill.add_argument("--old", type=Path, required=True)
    drill.add_argument("--current", type=Path, required=True)
    drill.add_argument("--out", type=Path, required=True)
    drill.add_argument("--previous-version", default="0.1.0")
    args = parser.parse_args()
    if args.action == "verify":
        if args.rollback and not args.installed:
            parser.error("--rollback requires --installed")
        print(json.dumps(verify(args.directory, args.public_key, internal=args.internal,
                                installed=args.installed, rollback=args.rollback), indent=2))
    elif args.action == "local-macos":
        version(VERSION)
        print(local_macos(args.binary.resolve(), VERSION, args.out.resolve()))
    elif args.action == "package":
        key = Path(os.environ["PREVIEW_SIGNING_KEY"]).resolve(strict=True)
        trusted = Path(os.environ["PREVIEW_TRUSTED_PUBLIC_KEY"]).resolve(strict=True)
        if key.is_relative_to(ROOT):
            raise ValueError("Keep production signing keys outside this checkout")
        sign_release(args.binary.resolve(), VERSION, args.out.resolve(), key, False)
        verify(args.out, trusted)
    else:
        if version(args.previous_version) >= version(VERSION):
            parser.error("The previous preview must be older than the current one")
        from rehearsal import rehearse
        with tempfile.TemporaryDirectory(prefix="aura-local-sign-") as tmp:
            key = keypair(Path(tmp))
            rehearse(args.old.resolve(), args.current.resolve(), args.out.resolve(),
                     args.previous_version, key, VERSION, sign_release, verify, public)


if __name__ == "__main__":
    main()
