"""Check an unmodified P0 logs file against the checked-in reference."""

import argparse
import hashlib
import json
from pathlib import Path

from workload import verify


REFERENCE = Path(__file__).resolve().parents[2] / "plans/gpui-baseline/fixtures/logs.json"


def verify_fixture(path):
    reference = json.loads(REFERENCE.read_text(encoding="utf-8"))
    width = reference["bytes_per_line"]
    count, remainder = divmod(path.stat().st_size, width)
    expected = reference["sha256_by_lines"].get(str(count))
    if remainder or not expected:
        raise ValueError("expected a complete P0 fixture of 12000 or 600000 lines")

    with path.open("rb") as stream:
        for number, record in reference["records"].items():
            if int(number) <= count:
                stream.seek((int(number) - 1) * width)
                if stream.read(width) != record.encode("utf-8"):
                    raise ValueError(f"reference mismatch at line {number}")
        stream.seek(0)
        result = verify(stream, count)
        # verify() shares a formatter with generate(). Pin the whole file too,
        # so an unnoticed change to both cannot silently replace the baseline.
        stream.seek(0)
        digest = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    if digest.hexdigest() != expected:
        raise ValueError(f"SHA-256 mismatch for {count} lines")
    return {**result, "sha256": expected}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(verify_fixture(args.file)))
    except (OSError, ValueError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
