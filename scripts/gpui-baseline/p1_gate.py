"""Fail closed when section 4 has only diagnostics or incomplete evidence."""
import argparse
import json
from pathlib import Path

from compare import compare

TARGETS = ("windows-x64", "linux-x64", "macos-arm64")
CHECKS = (
    "no_crashes", "ordered_output", "input_isolation", "no_duplicate_commands",
    "child_cleanup", "ime_preedit", "ime_candidates", "wide_and_combining", "emoji",
    "clipboard", "zoom", "mixed_dpi", "mouse", "vim", "tmux", "true_color", "shortcuts",
    "paced_10min", "resource_matrix", "shell_accounting", "switch_and_recovery",
    "physical_display_timing", "controlled_ssh_rtt", "input_batching_control",
)


def template():
    return {target: {"checks": dict.fromkeys(CHECKS), "evidence": "", "paired": None}
            for target in TARGETS}


def evaluate(data):
    if not isinstance(data, dict):
        raise ValueError("expected a platform matrix")
    missing = []
    performance = {}
    for name in TARGETS:
        entry = data.get(name, {})
        checks = entry.get("checks", {})
        if not isinstance(entry.get("evidence"), str) or not entry["evidence"].strip():
            missing.append(f"{name}:evidence")
        missing.extend(f"{name}:{key}" for key in CHECKS if checks.get(key) is not True)
        paired = entry.get("paired")
        if paired is None:
            performance[name] = "unmeasured"
            continue
        if paired.get("diagnostic_only") or paired["setup"]["platform"] != name:
            raise ValueError(f"{name}: expected same-platform paired measurements")
        performance[name] = compare(paired)["performance_only"]
    if performance["windows-x64"] != "pass":
        missing.append("windows-x64:paired_performance")
    return {"p2": "hold" if missing else "eligible_for_review",
            "performance": performance, "missing_or_failed": missing}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--template", type=Path)
    group.add_argument("--input", type=Path)
    args = parser.parse_args()
    try:
        if args.template:
            with args.template.open("x", encoding="utf8") as f:
                json.dump(template(), f, indent=2)
        else:
            report = evaluate(json.loads(args.input.read_text(encoding="utf-8-sig")))
            print(json.dumps(report, indent=2))
            if report["p2"] == "hold":
                raise SystemExit(1)
    except (KeyError, TypeError, ValueError, AttributeError, OSError) as error:
        parser.error(str(error))
