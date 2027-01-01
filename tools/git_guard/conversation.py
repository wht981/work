"""Offline ordinary-chat batch. Does not open accounts, dispatch work or sign acceptance."""
import argparse
from collections import Counter
from pathlib import Path
import json
import re
import subprocess
from typing import NamedTuple


class Line(NamedTuple):
    name: str
    branch: str
    feature: str
    cases: tuple
    join: tuple
    scope: tuple


ALL = tuple(range(1, 11))
LINES = {
    212: Line("V1", "feature/212-model-catalog", "HARNESS-001",
              (1, 2), (), (
                  "core/src/harness/",
                  "core/src/compose/tests/harness.rs",
              )),
    213: Line("V2", "feature/213-switch-model", "CHAT-021",
              (2, 5, 9), ("V1",), (
                  "core/src/chat/",
                  "core/tests/chat_model_switch.rs",
              )),
    214: Line("V3", "feature/214-conversation-send", "CHAT-010",
              (1, 2, 3, 10), ("V1", "V2"), (
                  "core/src/compose/chat.rs",
                  "core/src/compose/ports.rs",
                  "core/src/compose/ports/chat_harness.rs",
                  "core/src/compose/tests/chat_flow.rs",
                  "core/src/compose/tests/chat_replay.rs",
                  "core/src/dispatch/submit.rs",
                  "core/src/dispatch/send.rs",
              )),
    215: Line("V4", "feature/215-message-rebuild", "EVENTS-002",
              (4, 5, 9, 10), ("V3",), (
                  "core/src/events/",
                  "core/src/compose/events.rs",
                  "core/src/compose/incoming.rs",
                  "core/src/compose/ports/events_access.rs",
                  "core/src/compose/ports/snapshots.rs",
                  "core/src/compose/ports/snapshots/",
                  "core/src/compose/tests/projection.rs",
                  "core/src/compose/tests/subscriptions.rs",
              )),
    216: Line("V5", "feature/216-directed-control", "EXECUTION-002",
              (6, 7, 10), ("V3",), (
                  "core/src/dispatch/approval.rs",
                  "core/src/dispatch/stop.rs",
                  "core/src/dispatch/store/controls.rs",
                  "core/src/dispatch/tests/approval.rs",
                  "core/src/dispatch/tests/stop.rs",
                  "core/src/dispatch/tests/directed.rs",
                  "core/tests/runtime_controls.rs",
              )),
    217: Line("V6", "feature/217-reconcile-reopen", "CHAT-014",
              (8, 9, 10), ("V3", "V5"), (
                  "core/src/dispatch/reconcile.rs",
                  "core/src/dispatch/receipt.rs",
                  "core/src/dispatch/tests/reconcile.rs",
                  "core/src/dispatch/tests/receipts.rs",
                  "core/src/dispatch/tests/recovery.rs",
                  "core/src/dispatch/tests/reconnect.rs",
                  "core/tests/chat_recovery.rs",
              )),
    218: Line("V7", "test/218-conversation-journey", "CHAT-003",
              ALL, ("V1", "V2", "V3", "V4", "V5", "V6"), (
                  "core/tests/conversation_journey.rs",
                  "core/tests/conversation_journey/",
              )),
}


def proposals():
    return [f"{line.feature}@{n}={path}" for n, line in LINES.items() for path in line.scope]


def strict_lines():
    from continuity import LINES as continuity
    from bot_project import LINES as bot_project
    from client_wave import LINES as wave
    return {**continuity, **bot_project, **wave}


def planned(number):
    return LINES.get(number) or strict_lines().get(number)


def assignment(task):
    line = planned(task.get("issue"))
    if not line:
        return
    if task["branch"] != line.branch or sorted(task["scope"]) != sorted(line.scope):
        raise SystemExit(f"{line.name} 分支或独占范围与普通对话计划不符")
    key = line.feature if line.branch.startswith("feature/") else ""
    binding = task.get("feature_plan", "")
    if not isinstance(binding, str) or binding.partition(":")[0] != key:
        raise SystemExit(f"{line.name} 主功能与普通对话计划不符")
    if task["issue"] in strict_lines() and task.get("depends") != [task.get("base")]:
        raise SystemExit(f"{line.name} 须使用同一开工基线作为分工依赖")
    if line.branch.startswith("test/") and any(k.startswith("feature_") for k in task):
        raise SystemExit(f"{line.name} 独立测试不得取得功能回执")
    if not task["depends"]:
        raise SystemExit(f"{line.name} 须登记已合入的分工基线")


def dispatch_key(n, item, key, scope):
    line = planned(n)
    if not line:
        return key
    if item.get("number") != n or key != line.feature or set(line.scope) != scope:
        raise ValueError(f"#{n} 功能或写入范围不匹配")
    return "" if line.branch.startswith("test/") else key


def live_role(issue, key):
    """Re-read type and unique routing marker at dispatch, claim and PR time."""
    line = planned(issue.get("number"))
    if not line:
        return
    test = line.branch.startswith("test/")
    kind = "type:test" if test else "type:delivery"
    roles = {s["name"] for s in issue["labels"] if s["name"].startswith("type:")}
    if roles != {kind} or key != ("" if test else line.feature):
        raise SystemExit(f"{line.name} 角色或功能不匹配，需要 {kind}")
    marker = ("Work-Scenario: " if test else "Work-Feature: ") + line.feature
    body = (issue.get("body") or "").splitlines()
    markers = [s for s in body if re.match(r"(?i)^\s*Work-(?:Scenario|Feature)\s*:", s)]
    if body[:1] != [marker] or markers != [marker]:
        raise SystemExit(f"{line.name} 需要唯一首行 {marker}")


def expected(lines):
    return {f"{line.name.lower()}_j{case:02d}_{kind}" for line in lines
            for case in line.cases for kind in ("normal", "reject")}


def verify(lines, output):
    required = expected(lines)
    found = Counter()
    for row in output.splitlines():
        match = re.fullmatch(r"test (?:\w+::)*(v\d+_j\d+_\w+) \.\.\. (.+)", row)
        if match and match[1] in required:
            if match[2] != "ok":
                raise SystemExit("用例未通过 " + match[1])
            found[match[1]] += 1
    bad = sorted(name for name in required if found[name] != 1)
    if bad or not required:
        raise SystemExit("普通对话用例缺失、重复或空跑 " + " ".join(bad))
    return len(required)


def selected(root, *, line=None, complete=False):
    requested = [v for v in LINES.values() if line is None or v.name == line]
    ready = []
    for number, candidate in LINES.items():
        record = root / f"engineering/tasks/{candidate.branch}.json"
        if candidate not in requested or not record.is_file():
            continue
        task = json.loads(record.read_text(encoding="utf-8"))
        if task.get("issue") != number or (complete and task.get("status") != "ready"):
            raise SystemExit(f"#{number} 任务记录错配或未交付")
        assignment(task)
        ready.append(candidate)
    missing = [v.name for v in requested if v not in ready]
    if missing:
        message = "普通对话待交付 " + ", ".join(missing)
        if complete or line:
            raise SystemExit(message)
        print(message)
    return ready


def run(*, line=None, complete=False, env=None):
    lines = selected(Path("."), line=line, complete=complete)
    if not lines:
        return
    command = ["sh", "app/cargo.sh", "test", "--locked", "--offline", "-p", "records",
               "--color", "never", "--", "--format", "pretty",
               *(v.name.lower() + "_j" for v in lines)]
    result = subprocess.run(command, text=True, stdout=subprocess.PIPE, env=env)
    print(result.stdout, end="")
    result.check_returncode()
    count = verify(lines, result.stdout)
    print("普通对话离线测试", *(v.name for v in lines), count, "项通过，组合与本人验收另核")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--line", choices=[v.name for v in LINES.values()])
    group.add_argument("--complete", action="store_true")
    args = parser.parse_args()
    from quiet import isolated
    with isolated() as environment:
        run(line=args.line, complete=args.complete, env=environment)
