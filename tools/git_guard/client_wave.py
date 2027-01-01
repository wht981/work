"""Dispatch and offline acceptance for the client, task and reliability batch."""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import subprocess
from typing import NamedTuple

from guard import require


class Line(NamedTuple):
    name: str
    branch: str
    feature: str
    package: str
    join: tuple
    scope: tuple

    @property
    def target(self):
        return "wave_" + self.name.lower()


LINES = {
    316: Line("A1", "feature/316-client-installation", "HARNESS-001", "records",
              (), (
                  "core/src/harness/discovery.rs",
                  "core/src/harness/discovery/",
                  "core/tests/wave_a1.rs",
                  "core/tests/wave_a1/",)),
    317: Line("A2", "feature/317-client-pipes", "SESSION-006", "mock-pool",
              ("A1",), (
                  "runtime/process-pool/src/",
                  "runtime/process-pool/tests/wave_a2.rs",
                  "runtime/process-pool/tests/wave_a2/",)),
    318: Line("A3", "feature/318-codex-bridge", "SESSION-002", "mock-codex",
              ("A2",), (
                  "adapters/codex/src/",
                  "adapters/codex/tests/wave_a3.rs",
                  "adapters/codex/tests/wave_a3/",)),
    319: Line("A4", "feature/319-opencode-bridge", "HARNESS-001", "mock-acp",
              ("A2",), (
                  "adapters/acp/src/opencode/",
                  "adapters/acp/tests/wave_a4.rs",
                  "adapters/acp/tests/wave_a4/",)),
    320: Line("A5", "feature/320-kimi-bridge", "HARNESS-001", "mock-acp",
              ("A1", "A2",), (
                  "adapters/acp/src/kimi_code/",
                  "adapters/acp/tests/wave_a5.rs",
                  "adapters/acp/tests/wave_a5/",)),
    321: Line("A6", "feature/321-client-catalog", "HARNESS-001", "records",
              ("A1", "A3", "A4", "A5",), (
                  "core/src/harness/catalog.rs",
                  "core/src/harness/refresh.rs",
                  "core/src/harness/environments.rs",
                  "core/src/harness/selection.rs",
                  "core/src/harness/catalog/",
                  "core/tests/wave_a6.rs",
                  "core/tests/wave_a6/",)),
    322: Line("A7", "feature/322-client-stream", "EXECUTION-002", "records",
              ("A2", "A3", "A4", "A5",), (
                  "core/src/dispatch/approval.rs",
                  "core/src/dispatch/events.rs",
                  "core/src/dispatch/stop.rs",
                  "core/src/dispatch/reconcile.rs",
                  "core/src/compose/runtime/",
                  "core/tests/wave_a7.rs",
                  "core/tests/wave_a7/",)),
    323: Line("A8", "test/323-client-journey", "SESSION-006", "records",
              ("A1", "A2", "A3", "A4", "A5", "A6", "A7",), (
                  "tools/runtime-acceptance/client_wave/",
                  "core/tests/wave_a8.rs",
                  "core/tests/wave_a8/",)),
    324: Line("B1", "feature/324-task-proposal", "BOT-006", "records",
              (), (
                  "core/src/coordination/domain/director.rs",
                  "core/src/coordination/domain/proposal.rs",
                  "core/src/coordination/domain/proposal/",
                  "core/tests/wave_b1.rs",
                  "core/tests/wave_b1/",)),
    325: Line("B2", "feature/325-task-readiness", "PROJECT-005", "records",
              ("B1",), (
                  "core/src/project/domain/plan.rs",
                  "core/src/project/domain/dependency.rs",
                  "core/src/project/domain/readiness.rs",
                  "core/src/project/domain/readiness/",
                  "core/tests/wave_b2.rs",
                  "core/tests/wave_b2/",)),
    326: Line("B3", "feature/326-task-binding", "PROJECT-007", "records",
              ("B1", "B2",), (
                  "core/src/project/domain/links.rs",
                  "core/src/project/domain/links/",
                  "core/src/compose/project.rs",
                  "core/src/compose/project/",
                  "core/tests/wave_b3.rs",
                  "core/tests/wave_b3/",)),
    327: Line("B4", "feature/327-task-dispatch", "BOT-007", "records",
              ("B2", "B3", "A7",), (
                  "core/src/coordination/domain/selection.rs",
                  "core/src/coordination/domain/swarm.rs",
                  "core/src/coordination/domain/swarm/",
                  "core/src/dispatch/submit.rs",
                  "core/src/dispatch/send.rs",
                  "core/src/dispatch/grants.rs",
                  "core/tests/wave_b4.rs",
                  "core/tests/wave_b4/",)),
    328: Line("B5", "feature/328-task-revision", "DELIVERY-005", "records",
              ("B4",), (
                  "core/src/delivery/decision.rs",
                  "core/src/delivery/recheck.rs",
                  "core/src/delivery/decision/",
                  "core/src/project/domain/transition.rs",
                  "core/src/compose/delivery.rs",
                  "core/tests/wave_b5.rs",
                  "core/tests/wave_b5/",)),
    329: Line("B6", "test/329-task-journey", "PROJECT-006", "records",
              ("B1", "B2", "B3", "B4", "B5",), (
                  "tools/runtime-acceptance/task_wave/",
                  "core/tests/wave_b6.rs",
                  "core/tests/wave_b6/",)),
    330: Line("C1", "test/330-concurrency-budget", "SESSION-004", "records",
              (), (
                  "tools/runtime-acceptance/concurrency/",
                  "core/tests/wave_c1.rs",
                  "core/tests/wave_c1/",)),
    331: Line("C2", "test/331-reopen-consistency", "SESSION-006", "records",
              (), (
                  "tools/runtime-acceptance/reopen_consistency/",
                  "core/tests/wave_c2.rs",
                  "core/tests/wave_c2/",)),
    332: Line("C3", "test/332-history-budget", "EVENTS-001", "records",
              (), (
                  "tools/runtime-acceptance/history_budget/",
                  "core/tests/wave_c3.rs",
                  "core/tests/wave_c3/",)),
    333: Line("C4", "test/333-task-boundaries", "BOT-007", "records",
              ("B1", "B4", "B5",), (
                  "tools/runtime-acceptance/task_boundaries/",
                  "core/tests/wave_c4.rs",
                  "core/tests/wave_c4/",)),
}


def baseline(sha):
    from lifecycle import load_record
    for branch in ("test/252-bot-journey", "test/280-harness-journey",
                   "fix/295-subscription-basis", "chore/315-client-wave"):
        task = load_record(branch, sha)
        require(task["status"] == "ready", f"缺少批次前置交付 {branch}")


def require_bound(number, task):
    if number in LINES:
        from flow import launch
        require(str(number) in launch.load(), "本批须预留并绑定当前会话")
        launch.check(number, task)


def proposals():
    return [f"{line.feature}@{n}={scope}" for n, line in LINES.items()
            for scope in line.scope]


def selected(root, *, line=None, complete=False):
    from lifecycle import schema, record
    from flow.features.delivery import primary
    bases, found, missing = set(), [], []
    for entry in LINES.values():
        if line and line != entry.name:
            continue
        path = root / record(entry.branch)
        if not path.is_file():
            missing.append(entry.name)
            continue
        task = json.loads(path.read_text(encoding="utf-8"))
        schema(task, entry.branch, ready=complete)
        if entry.branch.startswith("feature/"):
            primary(task)
        bases.add(task["base"])
        found.append(entry)
    require(not (complete or line) or not missing, "缺少交付 " + " ".join(missing))
    require(not line or found, "未登记的工作线")
    require(len(bases) <= 1, "同批开工基线不一致，请核对分工")
    for sha in bases:
        baseline(sha)
    return found


def verify(entry, output):
    """Only trust one complete, unfiltered libtest binary per work line."""
    passed = Counter()
    summaries = []
    for row in output.splitlines():
        case = re.fullmatch(r"test (?:\w+::)*(\w+) \.\.\. (.+)", row)
        if case:
            require(case[2] == "ok", f"{entry.name} 失败或忽略 {case[1]}")
            passed[case[1]] += 1
        if row.startswith("test result:"):
            match = re.fullmatch(
                r"test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; "
                r"0 filtered out; finished in .+", row)
            require(match, f"{entry.name} 须提供完整测试汇总")
            summaries.append(int(match[1]))
    for suffix in ("normal", "reject"):
        name = entry.target + "_" + suffix
        require(passed[name] == 1, f"{entry.name} 缺少或重复 {name}")
    require(summaries == [sum(passed.values())], f"{entry.name} 汇总数量不匹配")
    return summaries[0]


def run(*, line=None, complete=False, env=None):
    rows = selected(Path("."), line=line, complete=complete)
    if not rows:
        return
    total = 0
    for entry in rows:
        args = ["sh", "app/cargo.sh", "test", "--locked", "--offline", "-p", entry.package,
                "--test", entry.target, "--color", "never", "--", "--format", "pretty"]
        result = subprocess.run(args, text=True, stdout=subprocess.PIPE, env=env)
        print(result.stdout, end="", flush=True)
        result.check_returncode()
        total += verify(entry, result.stdout)
    print("离线检查", *(row.name for row in rows), total, "项。真实接入与本人验收另核。")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--line", choices=[v.name for v in LINES.values()])
    group.add_argument("--complete", action="store_true")
    group.add_argument("--proposals", action="store_true")
    args = parser.parse_args()
    if args.proposals:
        print(*proposals(), sep="\n")
    else:
        from quiet import isolated
        with isolated() as environment:
            run(line=args.line, complete=args.complete, env=environment)
