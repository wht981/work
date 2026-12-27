"""Read-only inspection of a pinned rehearsal. No production executor."""
import argparse
from graphlib import TopologicalSorter
import json
from pathlib import Path
import tempfile

from rehearsal import engine, plan, store
from rehearsal.repository import isolated, refs, require, BRANCH
from .checks import examine, ERRORS


def batches(graph):
    sorter = TopologicalSorter(graph)
    sorter.prepare()
    waves = []
    while sorter.is_active():
        wave = list(sorter.get_ready())
        waves.append(wave)
        sorter.done(*wave)
    return waves


def inspect_proof(db, snapshot, report):
    """A changed dependency, order, input or tool invalidates the entire proof."""
    if snapshot["pending"]:
        return "inputs"
    if not report:
        return "missing"
    if (report.get("toolDigest") != store.fingerprint()
            or any(snapshot[k] != report.get(k) for k in ("baseSha", "dependencies", "candidates"))
            or report.get("status") == "stale"):
        return "stale"
    for step in report["checks"]:
        if step["status"] == "failed":
            name = step["name"]
            if name.startswith("merge-"):
                return "text"
            return {"architecture": "architecture", "install": "install",
                    "contract": "contract", "build": "compile",
                    "regression": "behavior", "cross-module": "behavior"}.get(name, "unknown")
    if report["status"] != "passed" or not store.valid_pass(report):
        return "incomplete"
    replay = engine.replay_merges(db, report)
    return "passed" if engine.matches_merges(report, replay) else "stale"


def inspect(branches, after, state, online, permits):
    heads = refs()
    require(branches and len(set(branches)) == len(branches) and all(
        BRANCH.fullmatch(b) and b in heads and b in branches for b in branches + list(permits)),
        "候选分支缺失、重复或授权指向未入选分支")
    snapshot = dict(baseSha=heads["main"], pending=[], candidates=[
        dict(branch=b, sha=heads[b], source="local", pr=None) for b in branches])
    details = {}
    with tempfile.TemporaryDirectory(prefix="work-queue-") as tmp, isolated(tmp) as db:
        tasks = plan.order(db, snapshot, after)
        try:
            report = None
            if state:
                with store.locked(state):
                    require(not (state / "report.json").is_symlink(), "不能引用外部报告")
                    report = store.load(state)
            proof = inspect_proof(db, snapshot, report)
            if report and proof not in ("inputs", "stale"):
                details = dict(tree=report.get("treeSha"), commit=report.get("combinationSha"),
                               failed=[s["name"] for s in report["checks"] if s["status"] == "failed"])

        except ERRORS:
            proof = "unknown"
    graph = snapshot["dependencies"]
    waves = batches(graph)
    rows = []
    for c in snapshot["candidates"]:
        b = c["branch"]
        blockers = {}
        if graph[b]:
            blockers["dependencies"] = "集成方"
        if proof != "passed":
            blockers[proof] = "组合复验方"
        facts = examine(tasks.get(b), b, heads[b], heads["main"], online, permits.get(b))
        blockers.update(facts.pop("blockers"))
        rows.append(dict(branch=b, sha=heads[b], after=graph[b], blockers=blockers,
                         next=next(iter(blockers.values()), "集成方人工复核"), **facts))
    latest = refs()
    require(all(latest.get(b) == heads[b] for b in ["main", *branches]), "盘点期间版本变化，请重跑")
    # Even independent branches cannot merge against a moving base.
    first = rows[0]
    return dict(mode="read-only", main=heads["main"], waves=waves, rehearsal=proof,
                pending=snapshot["pending"], evidence=details, rows=rows,
                nextCandidate=None if first["blockers"] else first["branch"])


def command(args):
    p = argparse.ArgumentParser(prog="git work lifecycle queue")
    mode = p.add_mutually_exclusive_group(required=True)
    mode.add_argument("--local", nargs="+", metavar="BRANCH")
    mode.add_argument("--simulate", action="store_true", help="仅使用内存中的合成目标")
    p.add_argument("--state", type=Path, help="#122 本地预演目录")
    p.add_argument("--after", action="append", default=[], metavar="CHILD=PARENT")
    p.add_argument("--online", action="store_true", help="加查真实 PR 和反馈，仅查询")
    p.add_argument("--permit", action="append", default=[], metavar="BRANCH=ID")
    a = p.parse_args(args)
    try:
        if a.simulate:
            require(not (a.state or a.after or a.online or a.permit), "合成演练不读取实际输入")
            from .simulation import demonstrate
            data = demonstrate()
        else:
            mapping = dict(s.split("=", 1) for s in a.permit)
            require(len(mapping) == len(a.permit) and (a.online or not mapping), "重复授权或未指定 --online")
            data = inspect(a.local, a.after, a.state, a.online, mapping)
    except ERRORS as exc:
        print(json.dumps(dict(mode="paused", reason=type(exc).__name__, nextCandidate=None)))
        return 2
    print(json.dumps(data, ensure_ascii=False, indent=2))
    return 0 if a.simulate or data["nextCandidate"] else 2
