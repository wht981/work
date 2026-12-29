"""#150 session continuity. Run named offline checks in their owning Cargo packages."""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import subprocess

from conversation import Line


LINES = {
    233: Line("W1", "feature/233-draft-conflicts", "CHAT-007",
              (1,), (), (
                  "core/src/chat/actions.rs",
                  "core/src/chat/actions/checkpoints.rs",
                  "core/src/chat/store.rs",
                  "core/src/chat/tests.rs",
                  "core/tests/draft_reopen.rs",
              )),
    234: Line("W2", "feature/234-session-preview", "SESSION-001",
              (2,), (), (
                  "core/src/harness/",
                  "core/src/compose/tests/harness.rs",
                  "core/tests/session_preview.rs",
              )),
    235: Line("W3", "feature/235-native-history", "SESSION-002",
              (3, 4, 5), ("W2",), (
                  "adapters/codex/src/",
                  "adapters/codex/tests/native_history.rs",
                  "adapters/acp/src/",
                  "adapters/acp/tests/native_history.rs",
              )),
    236: Line("W4", "feature/236-subscription-lifecycle", "SESSION-003",
              (6,), ("W2", "W3"), (
                  "core/src/events/",
                  "core/src/compose/events.rs",
                  "core/src/compose/ports/events_access.rs",
                  "core/src/compose/tests/subscriptions.rs",
                  "core/tests/session_subscription.rs",
              )),
    237: Line("W5", "feature/237-session-writer", "SESSION-004",
              (7,), (), (
                  "core/src/dispatch/",
                  "core/src/ledger.rs",
                  "core/src/compose/tests/writer.rs",
                  "core/tests/session_writer.rs",
              )),
    238: Line("W6", "feature/238-service-reopen", "SESSION-006",
              (8,), ("W5",), (
                  "runtime/process-pool/src/",
                  "runtime/process-pool/tests/service_reopen.rs",
                  "core/src/compose/runtime/",
                  "core/tests/service_reopen.rs",
              )),
    239: Line("W7", "feature/239-manual-retry", "CHAT-013",
              (9,), ("W1", "W5", "W6"), (
                  "core/src/chat/send.rs",
                  "core/src/chat/send/",
                  "core/src/chat/scenario_tests.rs",
                  "core/src/compose/chat.rs",
                  "core/src/compose/ports.rs",
                  "core/src/compose/tests/chat_replay.rs",
                  "core/tests/manual_retry.rs",
              )),
    240: Line("W8", "test/240-continuity-journey", "CHAT-003",
              tuple(range(1, 11)), ("W1", "W2", "W3", "W4", "W5", "W6", "W7"), (
                  "core/tests/continuity_journey.rs",
                  "core/tests/continuity_journey/",
                  "adapters/acp/tests/continuity_journey.rs",
              )),
}


# The two in-flight tasks were claimed before #263. Only their original tickets
# may be translated, never a partial new scope or a claim at a different base.
def rework_scope(task):
    from flow.features.dispatch import ticket
    n = task.get("issue") if isinstance(task, dict) else None
    extra = {237: "core/src/ledger.rs", 239: "core/src/compose/ports.rs"}
    base = "74251ba9d6915b4e3a3415b0441acba46acc30bf"
    if not isinstance(n, int) or n not in extra or task.get("base") != base:
        return task
    line = LINES[n]
    old = [p for p in line.scope if p != extra[n]]
    if (task.get("branch") != line.branch or task.get("depends") != [base]
            or task.get("scope") != old
            or task.get("feature_plan") != ticket(base, line.feature, n, old)):
        return task
    return dict(task, scope=list(line.scope),
                feature_plan=ticket(base, line.feature, n, line.scope))


def proposals():
    return [f"{line.feature}@{n}={path}" for n, line in LINES.items() for path in line.scope]


def selected(root, *, line=None, complete=False):
    from lifecycle import schema
    from flow.features.delivery import primary
    bases = set()
    ready = []
    missing = []
    for n, entry in LINES.items():
        if line and entry.name != line:
            continue
        record = root / f"engineering/tasks/{entry.branch}.json"
        if not record.is_file():
            missing.append(entry.name)
            continue
        task = json.loads(record.read_text(encoding="utf-8"))
        schema(task, entry.branch, ready=complete)
        if task.get("issue") != n:
            raise SystemExit(f"#{n} 任务编号错配")
        if entry.branch.startswith("feature/") and primary(task) != entry.feature:
            raise SystemExit(f"#{n} 分工回执错配")
        bases.add(task["base"])
        ready.append(entry)
    if len(bases) > 1:
        raise SystemExit("会话连续性各线开工基线不一致，须核对后再组合")
    if missing:
        message = "会话连续性待交付 " + ", ".join(missing)
        if complete or line:
            raise SystemExit(message)
        print(message)
    if line and not ready:
        raise SystemExit("未登记的工作线")
    return ready


def package(entry, case):
    if case in (4, 5):
        return "mock-acp"
    if case == 3 and entry.name == "W3":
        return "mock-codex"
    return "records"


def matrix(lines):
    result = {}
    for entry in lines:
        for case in entry.cases:
            names = result.setdefault(package(entry, case), set())
            names.update(f"{entry.name.lower()}_s{case:02d}_{kind}" for kind in ("normal", "reject"))
    return result


def verify(expected, output, *, reserved=None):
    found = Counter()
    for row in output.splitlines():
        match = re.fullmatch(r"test (?:\w+::)*(w\d+_s\d+_\w+) \.\.\. (.+)", row)
        if match and reserved and match[1] in reserved and match[1] not in expected:
            raise SystemExit("会话连续性用例出现在错误的包 " + match[1])
        if match and match[1] in expected:
            if match[2] != "ok":
                raise SystemExit("会话连续性用例未通过 " + match[1])
            found[match[1]] += 1
    wrong = sorted(name for name in expected if found[name] != 1)
    if wrong or not (expected or reserved):
        raise SystemExit("会话连续性用例缺失、重复或空跑 " + " ".join(wrong))
    return len(expected)


def run(*, line=None, complete=False, env=None):
    lines = selected(Path("."), line=line, complete=complete)
    if not lines:
        return
    count = 0
    groups = matrix(lines)
    reserved = set().union(*groups.values())
    filters = [v.name.lower() + "_s" for v in lines]
    # A second copy in a different crate must fail even in single-line mode.
    for crate in ("records", "mock-codex", "mock-acp"):
        names = groups.get(crate, set())
        cmd = ["sh", "app/cargo.sh", "test", "--locked", "--offline", "-p", crate,
               "--color", "never", "--", "--format", "pretty", *filters]
        result = subprocess.run(cmd, text=True, stdout=subprocess.PIPE, env=env)
        print(result.stdout, end="")
        result.check_returncode()
        count += verify(names, result.stdout, reserved=reserved)
    print("会话连续性离线测试", *(v.name for v in lines), count, "项通过，组合与本人验收另核")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--line", choices=[v.name for v in LINES.values()])
    group.add_argument("--complete", action="store_true")
    args = parser.parse_args()
    from quiet import isolated
    with isolated() as environment:
        run(line=args.line, complete=args.complete, env=environment)
