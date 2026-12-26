"""Rehearse and revalidate a single named group, never advance any ref."""
from pathlib import Path
import subprocess
import tempfile

from . import plan, store, validation
from .repository import isolated, refs, require


def fresh(report):
    if report["status"] == "stale" or report["toolDigest"] != store.fingerprint():
        return False
    heads = refs()
    base = report["baseSha"]
    if heads.get("main") != base:
        return False
    remote = {}
    if report["coverage"]["prCatalog"]:
        tip, remote = plan.live()
        if tip != base:
            return False
    for c in report["candidates"]:
        if c["source"] == "local":
            if heads.get(c["branch"]) != c["sha"]:
                return False
        else:
            p = remote.get(c["pr"])
            if not p or p["isCrossRepository"] is not False or (
                    p["headRefName"], p["headRefOid"]) != (c["branch"], c["sha"]):
                return False
    return True


def matches_merges(report, replay):
    count = len(report["candidates"])
    return (replay.get("combinationSha") == report.get("combinationSha")
            and replay.get("treeSha") == report.get("treeSha")
            and replay["checks"][:count] == report["checks"][:count])


def replay_merges(db, report):
    # No inherited output: a failed replay must not retain the old commit or tree.
    replay = dict(report, checks=[], evidence=[], status="incomplete")
    for key in ("preview", "combinationSha", "treeSha", "trustedTree", "reused"):
        replay.pop(key, None)
    validation.compose(db, replay)
    return replay


def revalidate(db, report):
    if report["status"] == "passed" and not matches_merges(report, replay_merges(db, report)):
        return store.incomplete(report, "merge replay mismatch, rerun required")
    return report


def check_locked(state):
    report = store.load(state)
    if report["status"] == "incomplete" and report.get("pending"):
        return store.save(state, report)
    try:
        if fresh(report):
            return report
    except (OSError, ValueError, KeyError, subprocess.SubprocessError):
        pass
    return store.save(state, store.stale(report))


def check(state):
    with store.locked(state):
        report = check_locked(state)
        if report["status"] == "passed":
            with isolated(state) as db:
                return store.save(state, revalidate(db, report))
        return report


def reusable(old, report, trusted):
    if not old or old["pending"] or not old["checks"] or old["status"] == "stale":
        return False
    if trusted is not None and trusted != old.get("trustedTree"):
        return False
    if old["status"] == "incomplete" and old["checks"][-1].get("reason") != "tree-not-trusted":
        return False
    return all(old.get(k) == report[k] for k in ("baseSha", "candidates", "dependencies"))


def prepare(state, db, branches, prs, after, old, trusted, force):
    snapshot, remote = plan.select(branches, prs)
    report = dict(schemaVersion=1, generatedAt=store.now(), **snapshot,
                  status="incomplete", checks=[], evidence=[], toolDigest=store.fingerprint(),
                  selectors=dict(local=branches, pr=list(prs), after=list(after)))
    store.save(state, report)
    try:
        tasks = plan.order(db, report, after)
    except ValueError:
        report["pending"].append("invalid dependency or missing history")
        tasks = {}
    report["eligibility"] = plan.eligibility(db, report, remote, tasks)
    if report["pending"] or not report["candidates"]:
        validation.record(report, "inputs", "incomplete", reason="unresolved-or-empty")
        return store.save(state, report)
    trusted_input = old if trusted is not None else None
    if trusted is not None:
        require(old and not old.get("pending") and old.get("treeSha") == trusted and old["status"] != "stale"
                and all(old.get(k) == report[k] for k in (
                    "baseSha", "candidates", "dependencies", "toolDigest")),
                "先按同一版本进行静态预演")
    if force or (old and old["toolDigest"] != report["toolDigest"]):
        old = None
    if reusable(old, report, trusted):
        cached = dict(old, eligibility=report["eligibility"], excluded=report["excluded"],
                      selectors=report["selectors"], coverage=report["coverage"], reused=True)
        cached = revalidate(db, cached)
        return store.save(state, cached if fresh(cached) else store.stale(cached))
    store.save(state, report)
    try:
        head = validation.compose(db, report, old)
        if head and validation.inspect(db, head, report):
            store.save(state, report)
            if trusted is not None:
                require(trusted == report["treeSha"] and matches_merges(trusted_input, report),
                        "信任的树或合并链与当前组合不符")
                report["trustedTree"] = trusted
            validation.suite(db, head, report, trusted)
        if any(c["status"] == "failed" for c in report["checks"]):
            report["status"] = "failed"
        elif store.valid_pass(report):
            report["status"] = "passed"
            report["preview"] = dict(action="preview", base=report["baseSha"],
                                     tree=report["treeSha"])
        if not fresh(report):
            report = store.stale(report)
    except (OSError, subprocess.SubprocessError, KeyboardInterrupt, ValueError) as error:
        report.pop("preview", None)
        report["status"] = "incomplete"
        validation.record(report, "interrupted", "incomplete", reason=type(error).__name__)
        store.save(state, report)
        raise
    return store.save(state, report)


def run(state, branches, prs=(), after=(), trusted=None, force=False):
    require(branches or prs, "请选择至少一项候选")
    with store.locked(state, create=True):
        old = None
        if (state / "report.json").exists():
            old = store.load(state)
            store.save(state, store.stale(old))
            store.atomic(state / "previous.json", store.serial(store.stale(old)))
        with isolated(state) as db:
            return prepare(state, db, branches, prs, after, old, trusted, force)


def rebuild(state, destination=None):
    with store.locked(state):
        report = check_locked(state)
        require(report["candidates"] and not report["pending"], "没有可重放的完整组合")
        if destination is not None:
            require(report["status"] == "passed", "只可预览已核对且通过的组合")
            store.outside(destination)
            require(not destination.exists(), "预览只能使用新目录")
        with isolated(state) as db:
            replay = replay_merges(db, report)
            if "combinationSha" in report and not matches_merges(report, replay):
                store.save(state, store.incomplete(report, "merge replay mismatch, rerun required"))
                raise ValueError("重建合并链、提交或文件树不一致")
            head = replay.get("combinationSha")
            if head:
                if not validation.inspect(db, head, replay):
                    replay["status"] = "failed"
            else:
                replay["status"] = "failed"
            if destination is not None:
                require(head and all(c["status"] == "passed" for c in replay["checks"]),
                        "静态复查失败")
                with tempfile.TemporaryDirectory(dir=destination.parent) as directory:
                    pair = Path(directory) / "pair"
                    pair.mkdir(mode=0o700)
                    db.export(report["baseSha"], pair / "main")
                    db.export(head, pair / "combined")
                    require(check_locked(state) == report, "报告或候选已变化")
                    pair.rename(destination)
                return report
            store.atomic(state / "replay.json", store.serial(replay))
            return replay
