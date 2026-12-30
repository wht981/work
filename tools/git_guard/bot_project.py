"""Single Bot and project/materials. Offline checks use records only."""
import argparse
from collections import Counter
from functools import lru_cache
import json
from pathlib import Path
import re
import subprocess

from conversation import Line
from guard import require

# #288 reserves these paths for the two already claimed lines.
REWORK_BASE = "40a0615b7f4c3780ae653ef55d69fc7c49b29c6e"
ADDITIONS = {
    246: ("core/src/coordination/port.rs", "core/src/coordination/tests.rs"),
    259: ("core/src/compose/mod.rs",),
}
ALL = tuple(range(1, 9))
LINES = {
    245: Line("B1", "feature/245-bot-config", "BOT-001", (1,),
              (), (
                  "core/src/coordination/domain/bots.rs",
                  "core/src/coordination/domain/bots/",
                  "core/src/coordination/store/bots.rs",
                  "core/src/compose/coordination_api.rs",
                  "core/src/compose/coordination_api/",
                  "core/tests/bot_config.rs",
                  "core/tests/bot_config/",
              )),
    246: Line("B2", "feature/246-bot-environment", "BOT-001", (2,),
              tuple("B1".split()), (
                  "core/src/harness/",
                  "core/src/compose/ports/coordination/facts.rs",
                  "core/src/compose/tests/harness.rs",
                  "core/tests/bot_environment.rs",
                  "core/tests/bot_environment/",
                  *ADDITIONS[246],
              )),
    247: Line("B3", "feature/247-bot-selection", "BOT-002", (3,),
              tuple("B1 B2".split()), (
                  "core/src/chat/",
                  "core/tests/bot_selection.rs",
                  "core/tests/bot_selection/",
              )),
    248: Line("B4", "feature/248-bot-send", "BOT-002", (4,),
              tuple("B2 B3 B6 B7".split()), (
                  "core/src/compose/chat.rs",
                  "core/src/compose/chat/",
                  "core/src/compose/ports/chat_harness.rs",
                  "core/src/compose/ports/chat_harness/",
                  "core/src/dispatch/",
                  "core/src/compose/tests/chat_flow.rs",
                  "core/tests/bot_send.rs",
                  "core/tests/bot_send/",
              )),
    249: Line("B5", "feature/249-bot-replies", "BOT-002", (5,),
              tuple("B3 B4".split()), (
                  "core/src/events/",
                  "core/src/compose/events.rs",
                  "core/src/compose/incoming.rs",
                  "core/src/compose/ports/events_access.rs",
                  "core/src/compose/ports/snapshots.rs",
                  "core/src/compose/ports/snapshots/",
                  "core/tests/bot_replies.rs",
                  "core/tests/bot_replies/",
              )),
    250: Line("B6", "feature/250-bot-lifecycle", "BOT-003", (6,),
              tuple("B1".split()), (
                  "core/src/coordination/domain/bot_state.rs",
                  "core/src/coordination/domain/bot_state/",
                  "core/src/coordination/domain/cleanup.rs",
                  "core/src/coordination/store/previews.rs",
                  "core/tests/bot_lifecycle.rs",
                  "core/tests/bot_lifecycle/",
              )),
    251: Line("B7", "feature/251-bot-memory", "BOT-004", (7,),
              tuple("B1".split()), (
                  "core/src/coordination/domain/memory.rs",
                  "core/src/coordination/domain/memory/",
                  "core/src/coordination/store/memory.rs",
                  "core/src/compose/ports/coordination.rs",
                  "core/src/compose/ports/coordination/memory.rs",
                  "core/tests/bot_memory.rs",
                  "core/tests/bot_memory/",
              )),
    252: Line("B8", "test/252-bot-journey", "BOT-002", ALL,
              tuple("B1 B2 B3 B4 B5 B6 B7".split()), (
                  "core/tests/bot_journey.rs",
                  "core/tests/bot_journey/",
              )),
    253: Line("P1", "feature/253-project-identity", "PROJECT-001", (1,),
              (), (
                  "core/src/project/domain/projects.rs",
                  "core/src/project/domain/projects/",
                  "core/src/project/store.rs",
                  "core/src/project/tests/projects.rs",
                  "core/tests/project_identity.rs",
                  "core/tests/project_identity/",
              )),
    254: Line("P2", "feature/254-project-links", "PROJECT-003", (2,),
              tuple("P1".split()), (
                  "core/src/project/domain/links.rs",
                  "core/src/project/domain/links/",
                  "core/src/project/domain/ports.rs",
                  "core/src/project/tests/links.rs",
                  "core/src/compose/project.rs",
                  "core/src/compose/ports/project.rs",
                  "core/tests/project_links.rs",
                  "core/tests/project_links/",
              )),
    255: Line("P3", "feature/255-material-versions", "FILES-001", (3,),
              (), (
                  "core/src/materials/domain/register.rs",
                  "core/src/materials/domain/browse.rs",
                  "core/src/materials/domain/versions.rs",
                  "core/src/materials/domain/catalog.rs",
                  "core/src/materials/store.rs",
                  "core/src/materials/tests/register.rs",
                  "core/src/materials/tests/browse.rs",
                  "core/src/materials/tests/versions.rs",
                  "core/tests/material_versions.rs",
                  "core/tests/material_versions/",
              )),
    256: Line("P4", "feature/256-material-references", "FILES-002", (4,),
              tuple("P3".split()), (
                  "core/src/materials/domain/references.rs",
                  "core/src/materials/domain/selection.rs",
                  "core/src/materials/tests/references.rs",
                  "core/src/materials/views.rs",
                  "core/tests/material_references.rs",
                  "core/tests/material_references/",
              )),
    257: Line("P5", "feature/257-material-location", "FILES-003", (5,),
              tuple("P1 P3".split()), (
                  "core/src/materials/domain/location.rs",
                  "core/src/materials/domain/access.rs",
                  "core/src/materials/domain/read.rs",
                  "core/src/materials/tests/location.rs",
                  "core/src/materials/tests/read.rs",
                  "core/src/materials/tests/location_inflight.rs",
                  "core/src/materials/tests/read_inflight.rs",
                  "core/src/compose/ports/materials.rs",
                  "core/tests/material_location.rs",
                  "core/tests/material_location/",
              )),
    258: Line("P6", "feature/258-material-revocation", "FILES-004", (6,),
              tuple("P4 P5".split()), (
                  "core/src/materials/domain/disclose.rs",
                  "core/src/materials/domain/source.rs",
                  "core/src/materials/tests/disclose.rs",
                  "core/src/materials/tests/source.rs",
                  "core/src/compose/materials.rs",
                  "core/tests/material_revocation.rs",
                  "core/tests/material_revocation/",
              )),
    259: Line("P7", "feature/259-project-context", "SESSION-005", (7,),
              tuple("P2 P4 P5 P6".split()), (
                  "core/src/compose/context/",
                  "core/tests/project_context.rs",
                  "core/tests/project_context/",
                  *ADDITIONS[259],
              )),
    260: Line("P8", "test/260-project-journey", "FILES-002", ALL,
              tuple("P1 P2 P3 P4 P5 P6 P7".split()), (
                  "core/tests/project_journey.rs",
                  "core/tests/project_journey/",
              )),
}


def _matches_claim(task, scope):
    from flow.features.dispatch import ticket
    n = task["issue"]
    line = LINES[n]
    return (task.get("branch") == line.branch and task.get("owner") == f"bp-{n}"
            and task.get("base") == REWORK_BASE and task.get("depends") == [REWORK_BASE]
            and task.get("scope") == list(scope)
            and task.get("feature_plan") == ticket(REWORK_BASE, line.feature, n, scope))


def check_rework_claim(task):
    n = task.get("issue")
    if isinstance(n, int) and n in ADDITIONS:
        require(_matches_claim(task, LINES[n].scope), f"#{n} 返工须保留原归属和基线，使用新范围及完整回执")


def rework_scope(task):
    """Reserve all new paths during migration. Never use this to validate delivery."""
    from flow.features.dispatch import ticket
    n = task.get("issue") if isinstance(task, dict) else None
    if not isinstance(n, int) or n not in ADDITIONS:
        return task
    line = LINES[n]
    prior = [p for p in line.scope if p not in ADDITIONS[n]]
    if not _matches_claim(task, prior):
        return task
    return dict(task, scope=list(line.scope), feature_plan=ticket(REWORK_BASE, line.feature, n, line.scope))


def proposals():
    return [f"{line.feature}@{n}={path}" for n, line in LINES.items() for path in line.scope]


@lru_cache(maxsize=8)
def baseline(sha):
    """Only immutable Git objects. Earlier delivery issues can still await user acceptance."""
    from continuity import LINES as earlier
    from lifecycle import load_record
    bases = set()
    for branch in ("chore/243-launch-reservation", "chore/261-bot-project-plan",
                   *(x.branch for x in earlier.values())):
        task = load_record(branch, sha)
        require(task["status"] == "ready", f"前置任务未交付 {branch}")
        if not branch.startswith("chore/"):
            bases.add(task["base"])
    require(len(bases) == 1, "会话连续性前置基线不一致")


def require_bound(n, task):
    if n in LINES:
        from flow import launch
        require(str(n) in launch.load(), f"#{n} 需先独占派工并按实际会话绑定")
        launch.check(n, task)


def selected(root, *, line=None, complete=False):
    from lifecycle import schema
    from flow.features.delivery import primary
    found, missing, bases = [], [], set()
    for n, entry in LINES.items():
        if line and line != entry.name:
            continue
        file = root / f"engineering/tasks/{entry.branch}.json"
        if not file.is_file():
            missing.append(entry.name)
            continue
        task = json.loads(file.read_text(encoding="utf-8"))
        schema(task, entry.branch, ready=complete)
        require(task.get("issue") == n, f"{entry.name} 工单错配")
        if entry.branch.startswith("feature/"):
            require(primary(task) == entry.feature, f"{entry.name} 预检回执错配")
        bases.add(task["base"])
        found.append(entry)
    require(len(bases) <= 1, "单 Bot 和项目材料开工基线不一致")
    if missing:
        require(not (line or complete), "尚未交付 " + " ".join(missing))
    require(not line or found, "未登记的工作线")
    for sha in bases:
        baseline(sha)
    return found


def expected(lines):
    return {f"{v.name.lower()}_c{i:02d}_{kind}" for v in lines
            for i in v.cases for kind in ("normal", "reject")}


def verify(lines, output):
    required = expected(lines)
    counts = Counter()
    for row in output.splitlines():
        match = re.fullmatch(r"test (?:\w+::)*([bp]\d+_c\d+_\w+) \.\.\. (.+)", row)
        if match and match[1] in required:
            require(match[2] == "ok", "单 Bot 或项目材料用例未通过 " + match[1])
            counts[match[1]] += 1
    bad = sorted(name for name in required if counts[name] != 1)
    require(required and not bad, "缺失、重复或空跑 " + " ".join(bad))
    return len(required)


def run(*, line=None, complete=False, env=None):
    lines = selected(Path("."), line=line, complete=complete)
    if not lines:
        return
    filters = [v.name.lower() + "_c" for v in lines]
    cmd = ["sh", "app/cargo.sh", "test", "--locked", "--offline", "-p", "records",
           "--color", "never", "--", "--format", "pretty", *filters]
    result = subprocess.run(cmd, text=True, stdout=subprocess.PIPE, env=env)
    print(result.stdout, end="")
    result.check_returncode()
    count = verify(lines, result.stdout)
    print("单 Bot 与项目材料离线", *(v.name for v in lines), count, "项通过，组合与本人验收另核")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--line", choices=[v.name for v in LINES.values()])
    group.add_argument("--complete", action="store_true")
    args = parser.parse_args()
    from quiet import isolated
    with isolated() as environment:
        run(line=args.line, complete=args.complete, env=environment)
