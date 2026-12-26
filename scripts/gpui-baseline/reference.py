"""Check an extracted d6ed0e9 reference before building or replaying it."""

import argparse
import hashlib
from pathlib import Path


COMPONENTS = Path(__file__).resolve().parents[2] / "plans/gpui-baseline/components.md"
# SHA-256 of the Git blobs, normalizing checkout line endings on Windows.
MANIFESTS = {
    "package.json": "9a8d040ccd8fcbf3075d3b8d5df49748de220da95bb268af3671abe3b8fdc7ae",
    "package-lock.json": "805ef980023d74a47f8e5123647f9fdaf21c4d0e067b342909177c5e523edb03",
    "src-tauri/Cargo.toml": "b090317efc9ec5f9c2d055d35d604589a0b35152153f1c44f3bc5929bedf25d4",
    "src-tauri/Cargo.lock": "b964bc21c9853cac39e0a40680f952ee43275f0b100abb03d1b78899f394d980",
    "src-tauri/tauri.conf.json": "68393661181e76ada462b8e430c8459cdd4b7c2b026e6fd620e1c0f96e8279e8",
}


def check(root):
    for name, expected in MANIFESTS.items():
        data = (root / name).read_bytes().replace(b"\r\n", b"\n")
        if hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f"{name} differs from the 0.4.2 reference")
    src = root / "src"
    files = sorted(path.relative_to(src).as_posix() for path in src.rglob("*.vue"))
    rows = COMPONENTS.read_text(encoding="utf-8").splitlines()
    listed = sorted(row.split("|")[1].strip() for row in rows
                    if row.startswith("| ") and row.split("|")[1].strip().endswith(".vue"))
    if len(files) != 30 or files != listed:
        raise ValueError(f"component list differs: {len(files)} files, {len(listed)} rows, "
                         f"unmatched {sorted(set(files) ^ set(listed))}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="path to the isolated 0.4.2 checkout")
    args = parser.parse_args()
    try:
        check(args.root)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print("0.4.2: five build inputs and all 30 Vue components matched")
