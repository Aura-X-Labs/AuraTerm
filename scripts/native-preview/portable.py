"""Prepare the unsigned Windows preview ZIP. Publishing is a separate step."""
from pathlib import Path
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

from packages import LICENSE, ROOT, digest, output
from release import VERSION


def package(binary: Path, out: Path):
    expected = f"AuraTerm Native Preview {VERSION} windows x86_64"
    if output(binary, "--version") != expected:
        raise ValueError(f"Expected {expected}")
    out.mkdir(parents=True, exist_ok=False)
    archive = out / f"AuraTerm-NativePreview-{VERSION}-windows-x64-portable.zip"
    readme = Path(__file__).with_name("portable.txt").read_text(encoding="utf-8")
    readme = readme.replace("@VERSION@", VERSION).replace("\n", "\r\n")
    # Preserve the portable executable name used by existing shortcuts.
    exe = "auraterm-native.exe"
    with ZipFile(archive, "x", compression=ZIP_DEFLATED) as z:
        z.write(binary, exe)
        z.write(LICENSE, "LICENSE")
        z.writestr("README.txt", readme.encode("utf-8-sig"))
    with tempfile.TemporaryDirectory() as temp, ZipFile(archive) as z:
        app = Path(z.extract(exe, temp))
        if z.testzip() or digest(app) != digest(binary) or output(app, "--version") != expected:
            raise ValueError("Portable archive verification failed")
    line = f"{digest(archive)}  {archive.name}\n"
    (out / "SHA256SUMS.txt").write_bytes(line.encode("ascii"))
    return line


if __name__ == "__main__":
    print(package(ROOT / "native/target/release/auraterm.exe", ROOT / "native/target/portable"), end="")
