"""Separate reachability, same-name backup, configured upstream and squash evidence."""
import time

from dashboard.common import BRANCH, caption, sha, utc
from dashboard.local import (blobs, current_task, divergence, git, history, incorporation,
                             references, valid)
from . import readers


def compare(base, tip):
    if not base or not tip:
        return None
    if base == tip:
        return dict(behind=0, ahead=0)
    try:
        behind, ahead = divergence(base, tip)
        return dict(behind=behind, ahead=ahead)
    except readers.ERRORS:
        return None


def missing(local, tips):
    """One graph traversal for the union. Do not infer zero from a shallow or partial graph."""
    if not tips or git("rev-parse", "--is-shallow-repository").strip() != b"false":
        return None
    args = sorted(local) + ["^" + oid for oid in sorted(set(tips.values()))]
    try:
        return {sha(s) for s in git("rev-list", "--stdin", data=("\n".join(args)+"\n").encode())
                .decode().splitlines()}
    except readers.ERRORS:
        return None


def unique(oid, unseen):
    if not oid or unseen is None:
        return None
    if oid not in unseen:
        return []
    # Every path outside the union is already reachable from some remote.
    return [c for c in git("rev-list", oid).decode().splitlines() if c in unseen]


def upstream(up, tips, heads):
    if up.startswith("refs/remotes/origin/"):
        return tips.get(up[len("refs/remotes/origin/"):])
    if up.startswith("refs/heads/"):
        return heads.get(up[len("refs/heads/"):], (None,))[0]
    return None


def advice(r):
    tree = r["tree"]
    if tree and (tree["state"] != "clean" or tree["operation"] or tree["prunable"] or tree["locked"]):
        return "执行方核实现场"
    if r["branch"] == "main":
        return "集成方核对主线"
    if not r["head"]:
        return "协调方核实本地缺项"
    if r["unpublished"] is None:
        return "核实远端覆盖"
    if r["unpublished"]:
        return "保留，执行方核对备份"
    if r["status"] == "active":
        return "执行方核实接续点"
    if r["integration"] in ("ancestor", "squash"):
        return "保留，另查归档条件"
    if any(p["head"] != r["head"] for p in r["prs"]):
        return "执行方核对 PR 版本"
    return "协调方查送审证据" if r["prs"] else "核对归属和交接"


def collect(online=False):
    heads, cached, ups, trees, tips, remote, prs, pulls = readers.start(online)
    main = heads["main"][0]
    changes = history(main)
    local = {oid for oid, _ in heads.values()} | {t["head"] for _, t in trees.values() if t["head"]}
    unseen = missing(local, tips)
    commits = {k: v[0] for k, v in heads.items() if BRANCH.fullmatch(k)}
    tasks = {k: valid(raw, k, k in changes) for k, raw in blobs(commits)}
    rows = {}
    for name in sorted(set(heads) | set(trees) | set(tips) | set(cached) | set(prs)):
        path, info = trees.get(name, (None, None))
        oid, stamp = heads.get(name, (None, None))
        if info and name.startswith(":detached:"):
            oid = info["head"]
            if oid:
                stamp = int(git("show", "-s", "--format=%ct", oid))
        if info and info["head"] != oid:
            raise ValueError("tree changed")
        tree = readers.inspect_tree(path, info) if info else None
        task, modified = current_task(path, name, tasks.get(name, {}))
        match = BRANCH.fullmatch(name)
        issue = int(match[1]) if match else None
        up = ups.get(name, "")
        tracked = upstream(up, tips, heads)
        ref = tips.get(name)
        delta = compare(main, oid or ref)
        merged = incorporation(main, oid, changes.get(name), delta and not delta["ahead"]) if oid else "unknown"
        if oid == main and name not in changes:
            merged = "at-main"
        entry = dict(branch=name, issue=issue, owner=caption(task.get("owner", "?"), 64),
                     status=task.get("status", "unknown"), head=oid, tree=tree,
                     committed=utc(stamp) if stamp is not None else None,
                     recorded=utc(modified) if modified is not None else None,
                     mainDelta=delta, remoteHead=ref, cachedHead=cached.get(name),
                     remoteDelta=compare(ref, oid), upstream=up or None,
                     upstreamHead=tracked, upstreamDelta=compare(tracked, oid),
                     unpublished=unique(oid, unseen), integration=merged,
                     mainCommit=changes[name][0] if name in changes else None,
                     prs=prs.get(name, []))
        entry["next"] = advice(entry)
        rows[name] = entry
    if (references() != (heads, cached) or readers.upstreams() != ups or readers.tree_index() != trees
            or (remote == "live" and readers.origin() != tips)):
        raise ValueError("inventory changed")
    return dict(version=1, observed=utc(time.time()), main=main,
                sources=dict(origin=remote, prs=pulls), rows=rows,
                counts=dict(local=len(heads), worktrees=len(trees),
                            detached=sum(k.startswith(":detached:") for k in trees),
                            noTree=len(heads.keys()-trees.keys()),
                            remote=len(tips) if remote == "live" else None,
                            openPRs=sum(map(len, prs.values())) if pulls == "live" else None,
                            unpublished=len(unseen) if unseen is not None else None))
