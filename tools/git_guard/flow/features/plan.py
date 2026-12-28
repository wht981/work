"""Compare planned or active claims in memory. Existing lifecycle rules remain authoritative."""
from collections import defaultdict
from itertools import combinations
import re

from ..brief import normalize, overlap
from .catalog import need
from .impact import select


def proposals(cards, lines):
    planned = {}
    for raw in lines:
        label, sep, path = raw.partition("=")
        match = re.fullmatch(r"([A-Z]+-[0-9]{3})(?:@([1-9][0-9]*))?", label)
        need(sep and path and match and match[1] in cards, "使用 功能编号[@工单号]=仓库相对路径")
        need(all(p not in ("", ".", "..", ".git") for p in path.casefold().removesuffix("/").split("/")),
             "请填写无歧义的仓库相对路径")
        try:
            scope = normalize(path)
        except SystemExit as exc:
            raise ValueError("拟写范围须为无通配符的仓库相对路径") from exc
        need(not overlap(scope, "engineering/tasks/"), "请缩小范围，任务记录由原流程管理")
        key = match[1]
        issue = int(match[2]) if match[2] else None
        row = planned.setdefault(label, dict(issue=issue, source="proposal", scope=[],
                                             features=[key], decision=cards[key]["decision"]))
        if scope not in row["scope"]:
            row["scope"].append(scope)
    return planned


def plan(cards, lines, active, *, dispatching=False):
    planned = proposals(cards, lines)
    rows = dict(planned)
    for task in active:
        primary = ""
        if "feature_plan" in task:
            from .delivery import primary as checked_key
            try:
                primary = checked_key(task)
            except SystemExit as exc:
                raise ValueError(f"在办任务 #{task['issue']} 回执异常，请核实") from exc
        keys = {primary: cards[primary]} if primary in cards else select(cards, issues=[task["issue"]])
        via = "issue"
        if not keys:
            keys = select(cards, scopes=task["scope"])
            via = "path"
        rows[task["branch"]] = dict(issue=task["issue"], scope=task["scope"], source="active",
                                    status=task["status"], features=sorted(keys), via=via)
    linked = defaultdict(set)
    for label, row in rows.items():
        for key in row["features"]:
            for case in cards[key]["cases"]:
                linked[case].add(label)
    cases = {c: sorted(group) for c, group in sorted(linked.items())
             if len(group) > 1 and (not planned or group.intersection(planned))}
    conflicts, related = [], set()
    for (left, a), (right, b) in combinations(rows.items(), 2):
        if planned and left not in planned and right not in planned:
            continue
        same = bool(a["issue"] and a["issue"] == b["issue"])
        paths = sorted({(x, y) for x in a["scope"] for y in b["scope"] if overlap(x, y)})
        if same or paths:
            conflicts.append(dict(left=left, right=right, sameIssue=same, paths=paths))
            related.update((left, right))
    visible = set(planned) | related | {k for v in cases.values() for k in v}
    result = dict(lines={k: r for k, r in rows.items() if not planned or k in visible},
                  conflicts=conflicts, shared=cases, checked=len(active),
                  clearOfOverlap=sorted((planned or rows).keys() - related))
    if dispatching:
        from .dispatch import prepare
        return prepare(cards, result, lines)
    return result


def display_plan(data):
    print("本机活跃分工", data["checked"], "· 只读预检，不领取、不放行。")
    for row in data["conflicts"]:
        reasons = ["同一工单"] if row["sameIssue"] else []
        if row["paths"]:
            x, y = row["paths"][0]
            reasons.append(f'{len(row["paths"])} 处重叠 · {x} ↔ {y}')
        print("先协调", row["left"], "与", row["right"], *reasons)
    if data["clearOfOverlap"]:
        print("未见工单或路径重叠", *data["clearOfOverlap"])
    for key, row in data["lines"].items():
        if row.get("decision") in ("待决定", "待定义", "延期"):
            print("产品范围", key, row["decision"])
    if data["shared"]:
        print("共同复验建议，单凭此项不阻止并行")
        for case, group in data["shared"].items():
            print(case, *(f"#{data['lines'][k]['issue']}" if data['lines'][k]['source'] == 'active'
                          else k for k in group))
    if "tickets" in data:
        print("预检基线", data["base"], "· 仍需核实同目标工单和授权")
        for key, numbers in data["related"].items():
            print("关联候选", key, *(f"#{n}" for n in numbers))
        for name, tag in data["tickets"].items():
            print(name, "--feature-plan", tag)
    print("完整路径、分支与匹配依据见 --json。")
