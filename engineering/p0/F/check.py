"""Compare complete, normalized observations. Never dispatch the input events."""
import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"重复 JSON 键 {key}")
        result[key] = value
    return result


def encode(value):
    # JSON distinguishes false from 0 and true from 1, unlike Python equality.
    return json.dumps(value, ensure_ascii=False, sort_keys=True, allow_nan=False)


def load(path):
    data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)
    if not isinstance(data, dict) or not data:
        raise ValueError(f"{path.name} 需要非空对象")
    encode(data)  # Reject non-finite numbers even in extra fields.
    return data


def validate(cases):
    for name, case in cases.items():
        expected = case["expected"]
        if not (case["initial"] and case["events"] and case["failure"]
                and case["priority"] in ("00-0", "00-1", "00-2", "后续")
                and set(expected) == {"calls", "evidence", "visible"}
                and isinstance(expected["calls"], list)
                and type(case["call_count"]) is int
                and len(expected["calls"]) == case["call_count"]
                and isinstance(expected["evidence"], list)
                and isinstance(expected["visible"], dict)):
            raise ValueError(f"{name} 样例字段或外部调用次数错误")


def differences(expected, actual, path=""):
    """Compare objects by field and ordered lists as complete observations."""
    if isinstance(expected, dict) and isinstance(actual, dict):
        for key in sorted(expected.keys() | actual.keys()):
            field = f"{path}.{key}" if path else key
            if key not in actual:
                yield field, "缺失"
            elif key not in expected:
                yield field, "多余"
            else:
                yield from differences(expected[key], actual[key], field)
    elif encode(expected) != encode(actual):
        yield path, f"预期 {encode(expected)}，实得 {encode(actual)}"


def check(cases, observations):
    expected = {name: case["expected"] for name, case in cases.items()}
    errors = list(differences(expected, observations))
    for field, message in errors:
        print(f"拒绝 {field}  {message}")
    print(f"比对 {len(cases)} 例，差异 {len(errors)} 处")
    return bool(errors)


def self_test(cases):
    good = load(ROOT / "good.json")
    bad = load(ROOT / "bad.json")
    if check(cases, good):
        raise ValueError("正确组与预期不一致")
    if set(bad) != set(cases):
        raise ValueError("错误组场景缺失或多余")
    caught = 0
    for name, case in cases.items():
        errors = list(differences(case["expected"], bad[name]))
        if [path for path, _ in errors] == [case["probe"]]:
            caught += 1
            print(f"拦截 {name}  {case['failure']}  [{case['probe']}] {errors[0][1]}")
        else:
            print(f"自检失败 {name}  预期只在 {case['probe']} 有差异，实得 {errors}")
    print(f"正确组 {len(good)}/{len(cases)} 通过，错误组 {caught}/{len(cases)} 精确拦截")
    return caught != len(cases)


def main():
    parser = argparse.ArgumentParser(description="P0-F 离线检查，默认自检两组模拟输出")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--list-00", action="store_true", help="按优先级列出 00 样例")
    mode.add_argument("--check", type=Path, metavar="FILE", help="比对整组观测 JSON")
    args = parser.parse_args()
    print("P0-F • 仅比对样例，产品正式验收未测")
    try:
        cases = load(ROOT / "cases.json")
        validate(cases)
        if args.list_00:
            for name, case in sorted(cases.items(), key=lambda item: item[1]["priority"]):
                if case["priority"].startswith("00-"):
                    print(f"{case['priority']}  {name}  外部调用 {case['call_count']} 次  防止{case['failure']}")
            return 0
        if args.check:
            return int(check(cases, load(args.check)))
        return int(self_test(cases))
    except (OSError, ValueError, KeyError, TypeError, RecursionError) as error:
        print(f"样例或输入无效，{error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
