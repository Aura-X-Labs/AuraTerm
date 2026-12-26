"""Build the locked native client and collect one real four-pane window check."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "native/Cargo.toml"
TARGETS = {
    "win32": "x86_64-pc-windows-msvc",
    "darwin": "aarch64-apple-darwin",
    "linux": "x86_64-unknown-linux-gnu",
}
MARKER = "AURATERM_WINDOW_SMOKE "
PANE = re.compile(
    r"pane-(\d+) bytes=(\d+) queue_peak=(\d+) max_lag_us=(\d+) close_us=(\d+)"
)


def probe(*args):
    """Only collect selected metadata. Avoid dumping full environment or shell output."""
    try:
        return subprocess.check_output(
            args, cwd=ROOT, text=True, encoding="utf-8", errors="replace",
            stderr=subprocess.DEVNULL, timeout=30
        ).strip()
    except (OSError, subprocess.SubprocessError):
        return None


def environment():
    rust = probe("rustc", "-vV") or ""
    host = next((s[6:] for s in rust.splitlines() if s.startswith("host: ")), None)
    info = {
        "system": platform.system(), "version": platform.version(),
        "machine": platform.machine(), "logical_cpus": os.cpu_count(),
        "host": host, "rustc": probe("rustc", "-V"), "cargo": probe("cargo", "-V"),
        "python": platform.python_version(), "node": probe("node", "-v"),
        "npm": probe(shutil.which("npm") or "npm", "-v"),
    }
    if sys.platform == "darwin":
        info.update(version=platform.mac_ver()[0], backend="Metal",
                    cpu=probe("sysctl", "-n", "machdep.cpu.brand_string"),
                    xcode=probe("xcodebuild", "-version"),
                    sdk=probe("xcrun", "--sdk", "macosx", "--show-sdk-version"),
                    metal_devices=probe("xcrun", "swift", "-e",
                                        "import Metal; print(MTLCopyAllDevices().map { $0.name })"))
    elif sys.platform == "win32":
        import winreg
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE,
                            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as key:
            info["cpu"] = winreg.QueryValueEx(key, "ProcessorNameString")[0].strip()
        sdk = Path(os.environ.get("ProgramFiles(x86)", "C:/Program Files (x86)"))
        info.update(backend="D3D11", sdk_fxc=sorted(
            path.parent.parent.name for path in sdk.glob("Windows Kits/10/bin/*/x64/fxc.exe")
        ))
    elif sys.platform == "linux":
        os_name = platform.freedesktop_os_release().get("PRETTY_NAME")
        cpu = Path("/proc/cpuinfo").read_text().splitlines()
        info.update(distribution=os_name, backend="Vulkan",
                    cpu=next((s.split(":", 1)[1].strip() for s in cpu
                              if s.startswith("model name")), None),
                    display="Wayland" if os.getenv("WAYLAND_DISPLAY") else
                            "X11" if os.getenv("DISPLAY") else None,
                    xkbcommon=probe("pkg-config", "--modversion", "xkbcommon"))
    return info


def build():
    # Read Cargo's actual executable path, including configured target directories.
    output = subprocess.check_output(
        ["cargo", "build", "--locked", "--manifest-path", str(MANIFEST),
         "--message-format=json-render-diagnostics", "--bin", "auraterm-native"],
        cwd=ROOT, text=True, encoding="utf-8"
    )
    for line in output.splitlines():
        item = json.loads(line)
        if (item.get("reason") == "compiler-artifact" and item.get("executable")
                and item["target"]["name"] == "auraterm-native"):
            return Path(item["executable"])
    raise ValueError("cargo did not report the native executable")


def parse_smoke(stdout, stderr):
    markers = [s[len(MARKER):] for s in stdout.splitlines() if s.startswith(MARKER)]
    if len(markers) != 1:
        raise ValueError("expected exactly one window smoke result")
    window = json.loads(markers[0])
    if not isinstance(window, dict) or window.get("panes") != 4:
        raise ValueError("incomplete four-pane smoke result")
    for name in ("width", "height", "scale_factor"):
        n = window.get(name)
        if type(n) not in (float, int) or not math.isfinite(n) or n <= 0:
            raise ValueError(f"invalid {name}")
    panes = []
    for line in stderr.splitlines():
        match = PANE.fullmatch(line)
        if match:
            keys = ("id", "bytes", "queue_peak", "max_lag_us", "close_us")
            panes.append(dict(zip(keys, map(int, match.groups()))))
    panes.sort(key=lambda p: p["id"])
    if [p["id"] for p in panes] != [1, 2, 3, 4] or any(not p["bytes"] for p in panes):
        raise ValueError("expected four distinct sessions with output and close metrics")
    return {"window": window, "sessions": panes}


def check(report):
    info = report["environment"]
    if not info["host"] or info["host"] != TARGETS.get(sys.platform):
        raise ValueError("expected a native Windows x64, macOS arm64 or Linux x64 toolchain")
    binary = build()
    report["binary"] = {"profile": "dev", "bytes": binary.stat().st_size,
                        "sha256": hashlib.sha256(binary.read_bytes()).hexdigest()}
    if sys.platform == "linux" and not info["display"]:
        raise ValueError("missing display, run under X11, Wayland or xvfb-run")
    if "ZED_HEADLESS" in os.environ:
        raise ValueError("unset ZED_HEADLESS for window tests")
    with tempfile.TemporaryDirectory(prefix="auraterm-smoke-") as tmp:
        start = time.monotonic()
        child = subprocess.run([str(binary), "--window-smoke"], cwd=tmp,
                               capture_output=True, text=True, encoding="utf-8",
                               errors="replace", timeout=60)
        report["smoke_wall_ms"] = round((time.monotonic() - start) * 1000)
        if child.returncode:
            print(child.stderr, file=sys.stderr)
            raise ValueError(f"window smoke exited with code {child.returncode}")
        report.update(parse_smoke(child.stdout, child.stderr))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="save the JSON report to a new file")
    args = parser.parse_args()
    if args.output and args.output.exists():
        parser.error("refusing to overwrite an existing report")
    changes = probe("git", "status", "--porcelain", "--", "native", "crates",
                    "src-tauri/src/zmodem/detector.rs", "scripts/gpui-baseline/p0.py")
    report = {
        "schema": 1, "passed": False, "utc": datetime.now(timezone.utc).isoformat(),
        "commit": probe("git", "rev-parse", "HEAD"),
        "native_dirty": bool(changes) if changes is not None else None,
        "lock_sha256": hashlib.sha256(MANIFEST.with_suffix(".lock").read_bytes().replace(
            b"\r\n", b"\n")).hexdigest(),
        "environment": environment(),
    }
    try:
        check(report)
        report["passed"] = True
    except subprocess.TimeoutExpired:
        report["error"] = "window smoke timed out after 60 seconds"
    except subprocess.CalledProcessError as error:
        report["error"] = f"cargo build failed with code {error.returncode}"
    except (OSError, ValueError) as error:
        report["error"] = str(error)
    result = json.dumps(report, indent=2, ensure_ascii=False, allow_nan=False)
    print(result)
    if args.output:
        with args.output.open("x", encoding="utf-8") as output:
            output.write(result + "\n")
    return int(not report["passed"])


if __name__ == "__main__":
    sys.exit(main())
