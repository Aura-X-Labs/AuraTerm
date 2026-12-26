"""Deterministic PTY workloads. No third-party packages or user configuration."""

import argparse
import json
import sys
import time
from contextlib import contextmanager
from pathlib import Path


def log_line(number):
    """UTF-8 and ANSI, fixed width, 1-based. No clock or random fields."""
    return (f"\x1b[38;2;{number % 256:03d};128;200m{number:09d} "
            "AuraTerm 中文 e\u0301 status=ok\x1b[0m\r\n").encode()


def generate(stream, count, rate):
    # Use absolute deadlines: never discard overdue lines or compound sleep drift.
    start = time.monotonic()
    for n in range(1, count + 1):
        stream.write(log_line(n))
        if rate:
            stream.flush()
            remaining = start + n / rate - time.monotonic()
            if remaining > 0:
                time.sleep(remaining)
    stream.flush()


def verify(stream, count):
    size = 0
    for n in range(1, count + 1):
        expected = log_line(n)
        if stream.read(len(expected)) != expected:
            raise ValueError(f"missing or corrupt record at line {n}, offset {size}")
        size += len(expected)
    if stream.read(1):
        raise ValueError(f"extra data after line {count}")
    return {"lines": count, "bytes": size}


@contextmanager
def raw_key():
    if not sys.stdin.isatty():
        raise ValueError("echo requires an interactive terminal")
    if sys.platform == "win32":
        import msvcrt

        def read():
            key = msvcrt.getwch()  # no line buffering or console echo
            if key in ("\0", "\xe0"):
                msvcrt.getwch()
                return None
            return key

        yield read
    else:
        import termios
        import tty

        fd = sys.stdin.fileno()
        original = termios.tcgetattr(fd)
        try:
            tty.setraw(fd)
            yield lambda: sys.stdin.read(1)
        finally:
            termios.tcsetattr(fd, termios.TCSADRAIN, original)


def echo(read, stream, count):
    stream.write(b"READY\r\n")
    stream.flush()
    n = 0
    while n < count:
        key = read()
        if key in ("", "\x03", "\x04", "\x1b"):
            break
        if key and "!" <= key <= "~":
            n += 1
            stream.write(f"{n:06d} {key}\r\n".encode("ascii"))
            stream.flush()


def positive(value):
    n = int(value)
    if n < 1 or n > 999_999_999:
        raise argparse.ArgumentTypeError("expected 1..999999999")
    return n


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    logs = commands.add_parser("logs", help="paced output, 10 minutes by default")
    logs.add_argument("--lines", type=positive, default=600000)
    logs.add_argument("--rate", type=positive, default=1000, help="lines per second")
    logs.add_argument("--file", type=Path, help="generate an unpaced binary fixture instead")
    check = commands.add_parser("verify", help="check an unmodified byte capture")
    check.add_argument("file", type=Path)
    check.add_argument("--lines", type=positive, default=600000)
    keys = commands.add_parser("echo", help="number printable ASCII keys, Esc exits")
    keys.add_argument("--keys", type=positive, default=500)
    args = parser.parse_args()
    try:
        if args.command == "echo":
            with raw_key() as read:
                echo(read, sys.stdout.buffer, args.keys)
        elif args.command == "verify":
            with args.file.open("rb") as stream:
                print(json.dumps(verify(stream, args.lines)))
        elif args.file:
            with args.file.open("xb") as stream:
                generate(stream, args.lines, 0)
        else:
            generate(sys.stdout.buffer, args.lines, args.rate)
    except (OSError, ValueError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
