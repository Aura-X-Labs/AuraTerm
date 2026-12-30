"""Read-only P4 decision report. Never publish or change default channels."""
import argparse
import json
from pathlib import Path

from release import ROOT, VERSION, version

REPORTS = ROOT / "plans/gpui-baseline/p4"
PLATFORMS = ("windows-x64", "linux-x64", "macos-arm64")


def blockers(platform, record, drill):
    reasons = []
    if record.get("version") != VERSION:
        reasons.append("different candidate")
    required = ["p1", "p3Online", "trustedSignature", "previousStableRetained", "syncStoppedForRestore"]
    if platform == "macos-arm64":
        required += ["sandbox", "notarization"]
    if platform == "windows-x64":
        required += ["msixInstall"]
    for item in required:
        if record.get(item) is not True:
            reasons.append(item)
    if record.get("openBlockers") != []:
        reasons.append("unresolved blockers")
    if len({v for v in record.get("userPreviews", []) if version(v) <= version(VERSION)}) < 2:
        reasons.append("two user previews recommended")
    if (drill.get("platform") != platform
            or not all(drill.get(name) is True for name in
                       ("install", "upgrade", "migration", "rollback", "smoke", "signedManifest", "tamperRejected"))):
        reasons.append("installation rehearsal")
    sequence = drill.get("sequence", [])
    if (len(sequence) != 3 or sequence[1] != VERSION or sequence[0] != sequence[2]
            or version(sequence[0]) >= version(VERSION)):
        reasons.append("version sequence")
    return reasons


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--require", choices=PLATFORMS)
    args = parser.parse_args()
    records = json.loads((REPORTS / "readiness.json").read_bytes())
    decisions = {}
    for platform in PLATFORMS:
        report = REPORTS / (platform + ".json")
        reasons = blockers(platform, records.get(platform, {}),
                           json.loads(report.read_bytes()) if report.exists() else {})
        decisions[platform] = {"decision": "hold" if reasons else "eligible for review", "reasons": reasons}
    print(json.dumps(decisions, indent=2))
    if args.require and decisions[args.require]["reasons"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
