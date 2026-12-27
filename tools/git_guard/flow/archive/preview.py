"""Assess committed tasks without checking out branches or refreshing refs."""
from collections import defaultdict
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import time

from dashboard.common import BRANCH, REPO, WEB, caption, epoch, require, sha
from dashboard.local import git, references, valid
from dashboard.sources import api, pages, relay
from issues import relation
from lifecycle import record

ERRORS = (KeyError, ValueError, TypeError, AttributeError, OSError, subprocess.SubprocessError)


REF_FORMAT = "--format=%(refname)%00%(objectname)%00%(symref)"


def exact_ref(raw, name, head):
    # for-each-ref also emits descendants and resolves symbolic refs to their target.
    return raw.splitlines() == [f"{name}\0{head}\0"]


def digest(data):
    return sha256(json.dumps(data, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def status(path):
    # No paths or file contents go into the report. Include ignored directories.
    raw = git("-C", str(path), "status", "--porcelain=v1", "-z", "--no-renames",
              "--ignored=matching", "--untracked-files=all", "--ignore-submodules=none")
    items = [entry[:2] for entry in raw.split(b"\0") if entry]
    return dict(tracked=sum(code not in (b"!!", b"??") for code in items),
                untracked=items.count(b"??"), ignored=items.count(b"!!"))


def trees():
    result = defaultdict(list)
    for row in git("worktree", "list", "--porcelain", "-z").strip(b"\0").split(b"\0\0"):
        facts = dict(field.partition(b" ")[::2] for field in row.split(b"\0"))
        name = facts.get(b"branch", b"").decode().removeprefix("refs/heads/")
        if not BRANCH.fullmatch(name):
            continue
        path = Path(facts[b"worktree"].decode())
        info = dict(location=sha256(facts[b"worktree"]).hexdigest(), head=facts[b"HEAD"].decode(),
                    occupied=b"locked" in facts or b"prunable" in facts)
        try:
            require(not path.is_symlink() and (path / ".git").exists())
            repo = Path(git("-C", str(path), "rev-parse", "--absolute-git-dir").decode().strip())
            info["occupied"] |= any((repo / flag).exists() for flag in (
                "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-apply",
                "rebase-merge", "sequencer", "index.lock", "BISECT_LOG"))
            info.update(status(path))
        except ERRORS:
            info["unknown"] = True
        result[name].append(info)
    return result


def online_state():
    """Join original heads to actual landings, never parse PR numbers from subjects."""
    pulls = defaultdict(list)
    for pr in pages("pulls?state=all&base=main&sort=created&direction=desc"):
        name = pr["head"]["ref"]
        if not BRANCH.fullmatch(name) or (pr["head"]["repo"] or {}).get("full_name") != REPO:
            continue
        require(pr["base"]["ref"] == "main" and pr["base"]["repo"]["full_name"] == REPO)
        try:
            final = relation(pr["body"], int(BRANCH.fullmatch(name)[1]))
        except SystemExit:
            final = None
        pulls[name].append(dict(number=pr["number"], head=sha(pr["head"]["sha"]),
                                merged=sha(pr["merge_commit_sha"]) if pr["merged_at"] else None,
                                state=pr["state"], final=final, updated=epoch(pr["updated_at"])))
    refs = {}
    for row in api("git/matching-refs/heads/"):
        require(row["ref"].startswith("refs/heads/") and row["object"]["type"] == "commit")
        name = row["ref"].removeprefix("refs/heads/")
        require(name not in refs)
        refs[name] = sha(row["object"]["sha"])
    require("main" in refs)
    return refs, pulls


def delta(start, end):
    return git("diff", "--raw", "--no-abbrev", "--no-renames", "--no-ext-diff",
               "--no-textconv", "-z", start, end, "--")


def ancestor(first, last):
    return git("merge-base", first, last).strip().decode() == first


def proof(branch, main, entry):
    original, landed = entry["head"], entry["merged"]
    require(ancestor(landed, main))
    parent = sha(git("rev-parse", landed + "^1").decode().strip())
    fork = sha(git("merge-base", parent, original).decode().strip())
    before, after = delta(fork, original), delta(parent, landed)
    path = ":" + record(branch)
    raw = git("show", original + path)
    task = valid(raw, branch, archived=True)
    exact = bool(before) and before == after
    matching = bool(task and task.get("status") == "ready" and
                    raw == git("show", landed + path) == git("show", main + path))
    return dict(patch=exact, task=matching, owner=caption(task.get("owner")),
                kind="merged" if ancestor(original, landed) else "squash",
                patchDigest=sha256(before).hexdigest())


def inspect(branch, main, head, pulls):
    result = dict(delivery="unknown", idle90d=False)
    merged = [pr for pr in pulls if pr["merged"]]
    if not merged:
        if pulls:
            result["delivery"] = "open" if any(p["state"] == "open" for p in pulls) else "closed_unmerged"
        return result
    if len(merged) != 1:
        return dict(result, reason="ambiguous_pr")
    pr = merged[0]
    result.update(pr=pr["number"], url=f"{WEB}/pull/{pr['number']}", original=pr["head"],
                  landed=pr["merged"], partial=pr["final"] is False)
    try:
        result.update(proof(branch, main, pr))
        if head != pr["head"]:
            result["delivery"] = "post_merge" if ancestor(pr["head"], head) else "diverged"
        elif result["patch"] and result["task"] and pr["final"] is not None:
            result["delivery"] = "partial" if result["partial"] else result["kind"]
    except ERRORS:
        result["reason"] = "incomplete_proof"
    return result


def assess(branch, heads, remote, pulls, worktrees, pending, now):
    main = heads["main"][0]
    local, stamp = heads.get(branch, (None, 0))
    upstream = remote.get(branch) if remote else None
    oid = local or upstream
    records = pulls.get(branch, [])
    result = inspect(branch, main, oid, records)
    result.update(branch=branch, head=local, remote=upstream, main=main,
                  issue=int(BRANCH.fullmatch(branch)[1]), worktrees=worktrees)
    last = max([stamp] + [p["updated"] for p in records])
    result["lastObserved"] = last or None
    result["idle90d"] = bool(last and now - last >= 90 * 86400)
    reasons = []
    if not remote or remote["main"] != main:
        reasons.append("offline_or_main_drift")
    if pending is None or branch in pending or any(p["state"] == "open" for p in records):
        reasons.append("occupied_or_unverified")
    if not oid:
        reasons.append("missing_branch")
    if local and upstream and local != upstream:
        reasons.append("remote_drift")
    if result["delivery"] not in ("squash", "merged"):
        reasons.append(result["delivery"])
    if len(worktrees) > 1:
        reasons.append("multiple_worktrees")
    for tree in worktrees:
        if tree["occupied"] or tree.get("unknown") or tree["head"] != local:
            reasons.append("unsafe_worktree")
        reasons.extend(k for k in ("tracked", "untracked", "ignored") if tree.get(k))
    try:
        require(bool(oid))
        unique = int(git("rev-list", "--count", oid, "--not", main, *([upstream] if upstream else [])))
        result["localOnly"] = unique if local else None
        anchor = "refs/archive/work/" + branch + "/" + oid
        refs = git("for-each-ref", REF_FORMAT, anchor).decode()
        result["anchor"] = anchor if exact_ref(refs, anchor, oid) else None
        if unique and not result["anchor"]:
            reasons.append("unique_commits")
    except ERRORS:
        reasons.append("objects_unverified")
    result["reasons"] = reasons
    result["restoration"] = "verify_archive" if result.get("anchor") else "no_verified_anchor"
    disposition = "blocked" if reasons else ("recoverable" if result["anchor"] else "archive_first")
    if reasons == ["partial"]:
        disposition = "keep"
    result["objects"] = dict(worktree=disposition if worktrees else "absent",
                             local=("worktree_first" if worktrees and not reasons else disposition) if local else "absent",
                             remote=("unknown" if remote is None else disposition if upstream else "absent"))
    result["plan"] = digest(result)
    return result


def preview(branches=None, online=False):
    heads, tracked = references()
    remote, pulls = None, {}
    if online:
        try:
            remote, pulls = online_state()
        except ERRORS:
            pass
    try:
        pending = set()
        for event in relay().values():
            if event["action"] not in ("pass", "agree") or (
                    event["target"] in heads and event["sha"] != heads[event["target"]][0]):
                pending.update((event["source"], event["target"]))
    except ERRORS:
        pending = None
    locations = trees()
    names = branches or sorted(set(heads) | set(remote or tracked) | set(locations))
    rows = [assess(b, heads, remote, pulls, locations.get(b, []), pending, int(time.time()))
            for b in names if BRANCH.fullmatch(b)]
    return dict(mode="read_only", authorized=False, main=heads["main"][0],
                online=remote is not None, rows=rows)
