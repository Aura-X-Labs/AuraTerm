"""Local P1 diagnostics. The measurements here cannot satisfy the display gate."""
import argparse
from collections import Counter
import hashlib
import json
import math
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import tempfile
import threading
import time

try:
    import psutil
except ImportError:
    psutil = None

ROOT = Path(__file__).resolve().parents[2]
MODES = ("stream", "idle", "quad", "scale1", "scale4", "ssh", "prompt")


def gpu_percent(tree):
    """Busiest physical engine across the tree. Missing counters are not zero."""
    if sys.platform != "win32":
        return None
    ids = ",".join(str(p.pid) for p in tree)
    script = (
        "$ids=@(" + ids + "); "
        "Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine | "
        "Where-Object { $ids -contains [int]($_.Name.Split('_')[1]) } | "
        "Group-Object { $_.Name -replace '^pid_[0-9]+_', '' } | "
        "ForEach-Object { ($_.Group | Measure-Object UtilizationPercentage -Sum).Sum } | "
        "Measure-Object -Maximum | Select-Object -ExpandProperty Maximum"
    )
    try:
        value = subprocess.check_output(["powershell.exe", "-NoProfile", "-Command", script],
                                        timeout=3, stderr=subprocess.DEVNULL, text=True)
        return float(value)
    except (OSError, subprocess.SubprocessError, ValueError):
        return None


def sample(child, count, visible, observed):
    tree = [child, *child.children(recursive=True)]
    observed.update(tree)
    for p in tree:
        p.cpu_percent()
    # The app counter excludes shells and ConPTY helpers. Context switches
    # include scheduling preemption and are not a count of timer firings.
    before = sum(child.num_ctx_switches())
    start = time.monotonic()
    time.sleep(1)
    switches = sum(child.num_ctx_switches()) - before
    cpu = sum(p.cpu_percent() for p in tree)
    seconds = time.monotonic() - start
    # USS excludes shared pages. Windows uses the private working set.
    rss = [p.memory_full_info().uss for p in tree]
    shell = [v for p, v in zip(tree, rss)
             if p.name().lower() in {"cmd.exe", "sh", "dash", "bash"}]
    if len(shell) != count:
        names = Counter(p.name() for p in tree)
        raise ValueError(f"expected {count} shells, observed {len(shell)}: {dict(names)}")
    return dict(total=count, visible=visible, processes=len(tree), shells=len(shell),
                uss_bytes=sum(rss), shell_uss_bytes=sum(shell),
                cpu_one_core_percent=round(cpu, 2), cpu_seconds=seconds,
                app_context_switches=switches,
                gpu=gpu_percent(tree))


def check(mode, result, resources, switches):
    if result.get("mode") != mode:
        raise ValueError("missing or incorrect result")
    if mode == "prompt":
        if result.get("launch_to_prompt_us", 0) <= 0:
            raise ValueError("missing prompt")
        return
    if mode.startswith("scale"):
        visible = int(mode[-1])
        expected = [(n, visible) for n in (1, 10, 50, 100) if n >= visible] + [(1, 1)]
        if ([(s["total"], s["visible"]) for s in resources] != expected
                or sorted(switches) != [10, 50, 100] or result.get("remaining") != 1):
            raise ValueError(f"incomplete scale sequence: {resources!r}, switches={switches!r}, "
                             f"remaining={result.get('remaining')!r}")
        return
    loads = result["load"]
    if len(loads) != {"stream": 1, "quad": 3}.get(mode, 0):
        raise ValueError("unexpected load count")
    for load in loads:
        if load["lines"] <= 0 or load["bytes"] != 64 * load["lines"]:
            raise ValueError("inconsistent synthetic output")
    if mode == "stream":
        if loads[0]["lines"] != 600000 or result["producer_us"] < 599999000:
            raise ValueError("incomplete paced stream")
    else:
        values = sorted(result["key_to_next_frame_us"])
        if len(values) != 500 or min(values) <= 0:
            raise ValueError("expected 500 numbered echoes")
        result.update(p50_us=statistics.median(values), p95_us=values[math.ceil(.95*len(values))-1])


def verify_cleanup(observed):
    # On Windows wait() opens a handle by PID. After the 100 -> 1 stage
    # those numbers may already belong to unrelated processes. is_running()
    # checks each original process's creation time as well as its PID.
    deadline = time.monotonic() + 3
    while observed:
        observed = {p for p in observed if p.is_running()}
        if not observed:
            return
        if time.monotonic() >= deadline:
            raise RuntimeError(f"{len(observed)} sampled processes survived exit")
        time.sleep(.05)


def run(binary, mode):
    args = [str(binary), "--p1", mode]
    if mode in ("idle", "quad"):
        args.append(sys.executable)
    report = dict(diagnostic_only=True, platform=platform.system(),
                  binary_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                  utc=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                  resources=[], switch_us={})
    observed = set()
    if mode.startswith("scale") and not psutil:
        raise RuntimeError("install psutil for process sampling")
    prompt = None
    started = time.perf_counter_ns()
    with tempfile.TemporaryFile() as err, subprocess.Popen(
        args, cwd=ROOT, stdout=subprocess.PIPE, stderr=err, text=True, encoding="utf8"
    ) as process:
        watchdog = threading.Timer(720 if mode == "stream" else 390, process.kill)
        watchdog.start()
        try:
            root = psutil.Process(process.pid) if mode.startswith("scale") else None
            for line in process.stdout:
                if line.strip() == "P1_PROMPT":
                    prompt = (time.perf_counter_ns()-started)//1000
                elif line.startswith("P1_SAMPLE "):
                    n, v = map(int, line.split()[1:])
                    report["resources"].append(sample(root, n, v, observed))
                elif line.startswith("P1_SWITCH "):
                    n, us = map(int, line.split()[1:])
                    report["switch_us"][n] = us
                elif line.startswith("P1_RESULT "):
                    if "result" in report:
                        raise ValueError("duplicate probe result")
                    report["result"] = json.loads(line.split(" ", 1)[1])
                    if prompt is not None:
                        report["result"]["launch_to_prompt_us"] = prompt
            code = process.wait()
            if code or "result" not in report:
                err.seek(0)
                errors = err.read().decode(errors="replace").splitlines()
                raise RuntimeError(f"{mode}: exit {code}, completed stages {report['switch_us']} "
                                   + "\n".join(errors)[-1200:])
            err.seek(0)
            report["close_us"] = [int(m[1]) for line in err
                                  if (m := re.match(rb"pane-\d+ .* close_us=(\d+)", line))]
            report["closed"] = len(report["close_us"])
            needed = 100 if mode.startswith("scale") else 4 if mode == "quad" else 1
            if report["closed"] != needed:
                raise ValueError("missing close records")
        finally:
            watchdog.cancel()
            if process.poll() is None:
                process.terminate()
    verify_cleanup(observed)
    check(mode, report["result"], report["resources"], report["switch_us"])
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("modes", choices=MODES, nargs="+")
    options = parser.parse_args()
    options.directory.mkdir(parents=True, exist_ok=True)
    for name in options.modes:
        path = options.directory / (name + ".json")
        if path.exists():
            parser.error(f"report exists: {path}")
        print("Starting", name, flush=True)
        binary = options.binary.resolve(strict=True)
        if name == "prompt":
            run(binary, name)  # prime caches
            runs = [run(binary, name) for _ in range(10)]
            values = [r["result"]["launch_to_prompt_us"] for r in runs]
            data = dict(diagnostic_only=True, warm_us=values, median_us=statistics.median(values),
                        runs=runs)
        else:
            data = run(binary, name)
        with path.open("x", encoding="utf8") as f:
            json.dump(data, f, separators=(",", ":"))
            f.write("\n")
        print("Verified", path, flush=True)
