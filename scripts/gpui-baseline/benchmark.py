"""Collect comparable Release diagnostics without changing the P1 acceptance gate."""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import tempfile

from fixture import verify_fixture
from p1 import ROOT, check


MODES = ("prompt", "idle", "quad", "ssh", "stream", "scale4", "scale1")


def save(path, data):
    with path.open("x", encoding="utf8") as output:
        json.dump(data, output, indent=2, allow_nan=False)
        output.write("\n")


def model_bench(examples, suffix):
    def invoke(name, *args):
        return subprocess.check_output([examples / (name + suffix), *args],
                                       cwd=ROOT, text=True).splitlines()[-1]

    with tempfile.TemporaryDirectory() as temp:
        fixture = Path(temp) / "logs.bin"
        subprocess.run([sys.executable, ROOT / "scripts/gpui-baseline/workload.py",
                        "logs", "--lines", "12000", "--file", fixture], check=True)
        verify_fixture(fixture)
        rounds = []
        for _ in range(3):
            row = json.loads(invoke("viewport"))
            replay = invoke("replay", fixture)
            match = re.fullmatch(r"80x24 history=10000 lines=12000 bytes=768000 parse_ms=([0-9.]+)", replay)
            if not match or not row["diagnostic_only"]:
                raise ValueError("invalid terminal replay")
            row["parse_ms"] = float(match[1])
            rounds.append(row)
    return rounds


def summarize(directory, binary):
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    result = dict(diagnostic_only=True, platform=platform.system(), arch=platform.machine(),
                  binary_sha256=digest)
    for mode in MODES:
        data = json.loads((directory / (mode + ".json")).read_text(encoding="utf8"))
        runs = data["runs"] if mode == "prompt" else [data]
        if len(runs) != (10 if mode == "prompt" else 1):
            raise ValueError(f"incomplete {mode}")
        for report in runs:
            if (report["binary_sha256"] != digest or report["platform"] != result["platform"]
                    or report["diagnostic_only"] is not True):
                raise ValueError(f"inconsistent build or platform for {mode}")
            expected = 100 if mode.startswith("scale") else 4 if mode == "quad" else 1
            times = report.get("close_us", [])
            if (report["closed"] != expected or len(times) != expected
                    or any(type(t) is not int or t < 0 for t in times)):
                raise ValueError(f"incomplete cleanup for {mode}")
            if mode.startswith("scale") and any(
                    row.get("shells") != row["total"] for row in report["resources"]):
                raise ValueError(f"incorrect shell count for {mode}")
            sample = report["result"]
            check(mode, sample, report["resources"], [int(n) for n in report["switch_us"]])
        if mode == "prompt":
            result["warm_median_us"] = statistics.median(
                run["result"]["launch_to_prompt_us"] for run in runs)
        elif mode.startswith("scale"):
            result[mode] = dict(resources=data["resources"], switch_us=data["switch_us"])
        elif mode == "stream":
            result[mode] = sample
        else:
            result[mode] = dict(p50_us=sample["p50_us"], p95_us=sample["p95_us"],
                                max_us=max(sample["key_to_next_frame_us"]))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--model-only", action="store_true")
    parser.add_argument("--summarize", action="store_true", help="check existing GUI reports only")
    args = parser.parse_args()
    release = args.release.resolve(strict=True)
    directory = args.directory.resolve()
    suffix = ".exe" if sys.platform == "win32" else ""
    binary = release / ("auraterm" + suffix)
    if not args.summarize:
        directory.mkdir(parents=True, exist_ok=False)
        rounds = model_bench(release / "examples", suffix)
        save(directory / "model.json", rounds)
        if args.model_only:
            return
        subprocess.run([sys.executable, ROOT / "scripts/gpui-baseline/p1.py",
                        binary, directory, *MODES], cwd=ROOT, check=True)
    save(directory / "summary.json", summarize(directory, binary))


if __name__ == "__main__":
    main()
