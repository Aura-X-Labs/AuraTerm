"""Summarize paired release measurements for one machine. No GUI automation."""

import argparse
import json
import math
import statistics
from pathlib import Path


SAMPLES = {"cold_ms": 10, "warm_ms": 10, "idle_ms": 500, "quad_ms": 500,
           "ssh_ms": 500, "rtt_ms": 1, "memory_10_mib": 1}


def template():
    return {
        "setup": {"platform": "", "machine": "", "gpu_driver": "", "scale": "",
                  "font": "", "grid": "", "scrollback": "", "shell": "",
                  "memory_method": "", "builds": "", "input_batching": ""},
        "rounds": [
            {"id": str(n), "webgl": None,
             "baseline": {k: [] for k in SAMPLES}, "gpui": {k: [] for k in SAMPLES}}
            for n in range(1, 4)
        ]
    }


def summarize(group):
    stats = {}
    for key, minimum in SAMPLES.items():
        values = group[key]
        if not isinstance(values, list) or len(values) < minimum:
            raise ValueError(f"{key} requires at least {minimum} samples")
        if any(type(v) not in (int, float) or not math.isfinite(v) or v <= 0 for v in values):
            raise ValueError(f"{key} requires positive, finite numbers")
        values = sorted(values)
        n = len(values)
        stats[key] = {"count": n, "min": values[0], "max": values[-1],
                      "p50": statistics.median(values), "p95": values[math.ceil(.95 * n) - 1]}
    return stats


def compare(data):
    for key in template()["setup"]:
        if not str(data["setup"][key] or "").strip():
            raise ValueError(f"missing setup.{key}")
    rounds = data["rounds"]
    if len(rounds) < 3 or len({r["id"] for r in rounds}) != len(rounds):
        raise ValueError("expected at least three distinct paired rounds")
    results = []
    for pair in rounds:
        if not isinstance(pair["webgl"], bool):
            raise ValueError("record the actual WebGL state for each round")
        old, new = summarize(pair["baseline"]), summarize(pair["gpui"])
        delta = {}
        for key, stat in [("quad_ms", "p95"), ("memory_10_mib", "p50"), ("warm_ms", "p50")]:
            base = old[key][stat]
            # Ignore only floating-point noise at exact decimal thresholds.
            delta[key] = round((new[key][stat] - base) * 100 / base, 10)
        results.append({"id": pair["id"], "webgl": pair["webgl"], "baseline": old,
                        "gpui": new, "change_percent": delta})

    # A sign reversal or crossing a gate cannot be averaged away.
    retest = len({r["webgl"] for r in results}) > 1
    improved = False
    regression = False
    for metric in ("quad_ms", "memory_10_mib", "warm_ms"):
        values = [r["change_percent"][metric] for r in results]
        low, high = min(values), max(values)
        retest |= low < 0 < high or low <= 10 < high
        regression |= high > 10
        if metric != "warm_ms":
            retest |= low <= -20 < high
            improved |= high <= -20
    decision = "retest" if retest else "pass" if improved and not regression else "stop"
    return {"performance_only": decision, "setup": data["setup"], "rounds": results}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--template", type=Path, help="create a blank JSON file")
    source.add_argument("--input", type=Path, help="summarize measured samples")
    args = parser.parse_args()
    try:
        if args.template:
            with args.template.open("x", encoding="utf-8") as stream:
                json.dump(template(), stream, indent=2)
            return
        report = compare(json.loads(args.input.read_text(encoding="utf-8-sig")))
        print(json.dumps(report, indent=2, allow_nan=False))
        if report["performance_only"] != "pass":
            raise SystemExit(1)
    except (KeyError, TypeError, ValueError, OSError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
