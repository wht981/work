"""P1-A observations, local to F. Never run a product or infer missing counters."""
import argparse
import copy
import json
import sys
from pathlib import Path

from check import differences, load, validate

ROOT = Path(__file__).resolve().parent
COLD = {"repeat", "collision", "spent", "disconnect", "reopen", "reconcile"}
RESTARTS = {"reopen": 2, "restore": 1, "old-window": 1, "late-b": 1,
            "manual-defer": 1, "manual-return": 1}


def scenarios():
    cases = load(ROOT / "cases.json")
    validate(cases)
    selected = {k: v for k, v in cases.items() if v["priority"].startswith("00-")}
    for name, decision in (("manual-defer", "暂缓@C"), ("manual-return", "退回@C")):
        draft = dict(cases["restore"]["initial"]["draft"], selection=[2, 6])
        saved = dict(draft, decision=decision)
        selected[name] = {
            "initial": {"draft": draft, "report": "甲/来源X/事件7/C/回车通过"},
            "events": ["手选报告并展开版本与依据", decision, "返回原文",
                       "完全退出，等宿主结束", "同一档案重新启动并读回"],
            "expected": {
                "calls": [],
                "evidence": ["X:7:甲:C:回车通过", decision, "架构@A:修订4:未发送"],
                "visible": {"opened": "甲:C:来源X:事件7:回车通过",
                            "returned": saved, "reopened": saved},
            },
        }
    reconcile = copy.deepcopy(cases["disconnect"])
    reconcile["initial"]["lookup"] = "另有一次只读核对 r3 的许可，模拟连接可用"
    reconcile["events"] += ["按原尝试只读核对一次，返回无证据"]
    reconcile["expected"]["evidence"].append("r3 核对结果不足")
    selected["reconcile"] = reconcile
    return selected


def expectations():
    results = {}
    for name, case in scenarios().items():
        # h1, h2, ... are local names assigned to distinct host process handles.
        hosts = []
        for i in range(1, RESTARTS.get(name, 0) + 2):
            hosts.extend([f"start:h{i}", f"exit:h{i}"])
        # A single send only after reopening must not pass a total-count check.
        calls = ["h1:" + call for call in case["expected"]["calls"]]
        results[name] = dict(case["expected"], hosts=hosts, calls=calls,
                             starts=["h1:service1"] if name in COLD else [],
                             reads=["h1:查询:r3"] if name == "reconcile" else [])
    return results


def main():
    parser = argparse.ArgumentParser(description="P1-A 独立观测，默认列出输入与判据")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--inputs", action="store_true", help="只导出合成初始条件和事件")
    mode.add_argument("--check", type=Path, help="逐项对比完整观测 JSON")
    args = parser.parse_args()
    try:
        if args.inputs:
            inputs = {key: {"initial": case["initial"], "events": case["events"]}
                      for key, case in scenarios().items()}
            print(json.dumps(inputs, ensure_ascii=False, indent=2))
            return 0
        print("P0-F R2 · 不启动产品，结果仅适用于输入记录")
        expected = expectations()
        if not args.check:
            for name, case in scenarios().items():
                row = expected[name]
                print(f"{name}  启动 {len(row['starts'])}  派发 {len(row['calls'])}  "
                      f"只读 {len(row['reads'])}  重开 {RESTARTS.get(name, 0)}  "
                      + " → ".join(case["events"]))
            return 0
        errors = list(differences(expected, load(args.check)))
        for key, message in errors:
            print(f"拒绝 {key}  {message}")
        print(f"比对 {len(expected)} 例，差异 {len(errors)} 处")
        return int(bool(errors))
    except (OSError, ValueError, KeyError, TypeError, RecursionError) as error:
        print(f"样例或输入无效，{error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
