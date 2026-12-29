"""Paired timing for a local usability test. No application or network access."""
import argparse
from collections import Counter
from dataclasses import asdict, dataclass
import json
from pathlib import Path
from statistics import median
import time


TASKS = {
    "layout": "从空窗口恢复四屏，确认四个目标、布局比例和焦点",
    "device": "核对有效波特率，发 00 0D 0A 80 FF，并在两屏定位同一事件",
    "ops": "四屏定位请求 ID，断线后恢复指定隧道并核对其余连接",
    "share": "邀请、批准只读、授权控制、撤权、断线、重新加入并再次审批",
    "bookmarks": "发布两版合成书签，接收第二版并验证旧版不再被使用",
}
REASONS = ("完成", "找不到入口", "目标不明确", "参数或字节错误", "连接失败",
           "权限或审批", "无法定位事件", "需重复分发", "其他")


@dataclass
class Attempt:
    path: str
    seconds: float
    steps: int
    misdirected: int
    result: str


def summarize(pairs):
    # Failed attempts count toward safety and abandonment. Compare speeds
    # only within pairs in which both workflows reached the same goal.
    pairs = [{a.path: a for a in pair} for pair in pairs]
    finished = [p for p in pairs if all(a.result == REASONS[0] for a in p.values())]
    report = {"pairs": len(pairs), "both_finished": len(finished)}
    for path in ("baseline", "preview"):
        runs = [p[path] for p in pairs]
        report[path] = {
            "misdirected": sum(a.misdirected for a in runs),
            "abandoned": dict(Counter(a.result for a in runs if a.result != REASONS[0])),
            "median_seconds": median(p[path].seconds for p in finished) if finished else None,
            "median_steps": median(p[path].steps for p in finished) if finished else None,
        }
    for metric in ("seconds", "steps"):
        ratios = [getattr(p["preview"], metric) / getattr(p["baseline"], metric)
                  for p in finished if getattr(p["baseline"], metric)]
        report["median_" + metric + "_saved_pct"] = round((1 - median(ratios)) * 100, 1) if ratios else None
    return report


def number(prompt, maximum=None):
    while True:
        text = input(prompt).strip()
        if text.isdecimal() and len(text) <= 7 and (maximum is None or int(text) <= maximum):
            return int(text)
        print("请输入范围内的非负整数。")


def measure(path):
    name = "原流程" if path == "baseline" else "本次预览"
    input(f"{name}，恢复初始条件后按回车开始。")
    start = time.monotonic()
    input("完成或放弃后立即按回车。")
    duration = round(time.monotonic() - start, 3)
    print("  ".join(f"{i} {reason}" for i, reason in enumerate(REASONS)))
    result = REASONS[number("结果编号 > ", len(REASONS) - 1)]
    steps = number("实际操作步数 > ")
    wrong = number("误发次数，含错误设备、字节或未获授权的写入 > ")
    return Attempt(path, duration, steps, wrong, result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=TASKS)
    parser.add_argument("output", type=Path, help="New JSON file outside the repository")
    parser.add_argument("--pairs", type=int, default=1)
    args = parser.parse_args()
    if args.pairs < 1:
        parser.error("--pairs must be positive")
    print(TASKS[args.task])
    print("仅使用隔离测试环境。由观察员计时，按同一口径记录两条路径。")
    pairs = []
    with args.output.open("x", encoding="utf8") as out:
        for i in range(args.pairs):
            order = ("baseline", "preview") if i % 2 == 0 else ("preview", "baseline")
            pairs.append([measure(p) for p in order])
            record = {"task": args.task, "runs": [[asdict(a) for a in pair] for pair in pairs],
                      "summary": summarize(pairs)}
            out.seek(0)
            json.dump(record, out, ensure_ascii=False, indent=2)
            out.truncate()
            out.flush()
    print(json.dumps(record["summary"], ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
