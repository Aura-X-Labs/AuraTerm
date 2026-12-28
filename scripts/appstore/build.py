"""Build the arm64 Mac App Store binary with a local GPUI override."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
NATIVE = ROOT / "native"
OUT = NATIVE / "target/appstore"


def gpui_override():
    # macOS 12+ uses NSVisualEffectView. Remove the private pre-12 WindowServer
    # fallback and the two undocumented diagonal resize cursor selectors.
    lock = tomllib.loads((NATIVE / "Cargo.lock").read_text())
    gpui, = (p for p in lock["package"] if p["name"] == "gpui")
    name = "gpui-" + gpui["version"]
    cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    cache = cargo / "registry/cache"
    archive = next(p for p in cache.glob(f"*/{name}.crate")
                   if hashlib.sha256(p.read_bytes()).hexdigest() == gpui["checksum"])
    patch = HERE / "gpui-macos.patch"
    dest = OUT / (name + "-" + hashlib.sha256(patch.read_bytes()).hexdigest()[:12])
    if not dest.exists():
        with tempfile.TemporaryDirectory(dir=OUT) as td:
            with tarfile.open(archive) as crate:
                crate.extractall(td, filter="data")
            source = Path(td) / name
            subprocess.run(["patch", "-p1", "-i", patch], cwd=source, check=True)
            source.rename(dest)
    return dest


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    manifest = ["--locked", "--manifest-path", str(NATIVE / "Cargo.toml")]
    subprocess.run(["cargo", "fetch", *manifest, "--target", "aarch64-apple-darwin"], check=True)
    config = "paths = " + json.dumps([str(gpui_override())])
    subprocess.run(["cargo", "build", *manifest, "--config", config, "--release",
                    "--features", "mac-app-store,gpui/runtime_shaders"],
                   env={**os.environ, "CARGO_TARGET_DIR": str(NATIVE / "target")}, check=True)
    binary = NATIVE / "target/release/auraterm-native"
    if subprocess.check_output(["lipo", "-archs", binary]).strip() != b"arm64":
        raise SystemExit("Expected an arm64 executable")
    data = binary.read_bytes()
    for symbol in (b"CGSMainConnectionID", b"CGSSetWindowBackgroundBlurRadius", b"_windowResizeNorth"):
        if symbol in data:
            raise SystemExit(f"Unsupported macOS API in executable: {symbol!r}")
    if b"local=blocked" not in subprocess.check_output([binary, "--store-policy-check"]):
        raise SystemExit("Local shell policy failed")
    # A running process can still reference the previous executable.
    with tempfile.TemporaryDirectory(dir=OUT) as tmp:
        staged = Path(tmp) / binary.name
        shutil.copy2(binary, staged)
        staged.replace(OUT / binary.name)


if __name__ == "__main__":
    main()
