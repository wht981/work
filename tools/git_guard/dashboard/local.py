"""Inventory committed objects separately from optional working copies."""
from io import BytesIO
from pathlib import Path
import re
import subprocess

from lifecycle import ROOT, record, schema, no_overlap
from .common import BRANCH, caption, decode, read_file, require, run, sha, utc


def git(*args, data=b""):
    return run("git", "-c", "core.fsmonitor=false", *args, data=data, foreign_tree=args[:1] == ("-C",))


def blobs(refs):
    requests = "".join(f"{oid}:{record(name)}\n" for name, oid in refs.items())
    stream = BytesIO(git("cat-file", "--batch", data=requests.encode()))
    for name in refs:
        line = stream.readline().split()
        if line[-1] == b"missing":
            continue
        size = int(line[-1])
        raw = stream.read(size)
        require(stream.read(1) == b"\n")
        if line[1] == b"blob" and size <= 2**20:
            yield name, raw


def valid(raw, name, archived=False):
    try:
        task = decode(raw)
        schema(task, name, archived=archived)
        return task
    except (SystemExit, ValueError, TypeError, AttributeError, KeyError, RecursionError):
        return {}


def history(main):
    # Match the entire first-parent delta, including file modes, old and new blobs.
    # A task file alone is insufficient when a retained branch has advanced.
    log = git("log", "--first-parent", "--format=>%H %ct %s", "--raw", "--no-abbrev",
              "--no-renames", "--no-ext-diff", "--no-textconv", main)
    changes = {}
    for block in (b"\n" + log).split(b"\n>")[1:]:
        meta, _, raw = block.partition(b"\n")
        oid, stamp, *title = meta.split(b" ", 2)
        subject = title[0] if title else b""
        pr = re.search(rb"\(#([0-9]+)\)$", subject)
        diff = raw.strip(b"\n")
        for line in diff.splitlines():
            path = line.partition(b"\t")[2].decode(errors="replace")
            if re.fullmatch(ROOT + r"[a-z0-9-]+/[a-z0-9-]+\.json", path):
                changes.setdefault(path[len(ROOT):-5], (oid.decode(), utc(int(stamp)),
                                                        int(pr[1]) if pr else None, diff))
    return changes


def summary(task):
    return dict(owner=caption(task.get("owner", "?"), 36), goal=caption(task.get("goal", "?")),
                task=task.get("status", "unknown"), scopeCount=len(task.get("scope", [])))


def worktrees():
    trees, detached = {}, []
    for entry in git("worktree", "list", "--porcelain", "-z").strip(b"\0").split(b"\0\0"):
        data = dict(item.partition(" ")[::2] for item in entry.decode().split("\0"))
        path = Path(data["worktree"])
        name = data.get("branch", "").removeprefix("refs/heads/")
        try:
            require((path / ".git").exists())
            status = git("-C", str(path), "status", "--porcelain", "-z", "--untracked-files=normal",
                         "--ignore-submodules=dirty")
            state = "dirty" if status else "clean"
        except (ValueError, subprocess.SubprocessError, OSError):
            state = "unknown"
        if name:
            trees[name] = (path, state, data.get("HEAD"))
        elif data.get("HEAD"):
            detached.append(dict(sha=sha(data["HEAD"]), tree=state))
    return trees, detached


def current_task(path, name, committed):
    if not path or not BRANCH.fullmatch(name):
        return committed, None
    file = path / record(name)
    try:
        require(file.resolve() == path.resolve() / record(name))
        raw = read_file(file)
        return valid(raw, name), int(file.stat().st_mtime)
    except (ValueError, OSError, RuntimeError):
        return {}, None


def divergence(main, oid):
    behind, ahead = git("rev-list", "--left-right", "--count", main + "..." + oid).split()
    return int(behind), int(ahead)


def incorporation(main, oid, change, is_ancestor):
    if is_ancestor:
        return "ancestor"
    if change:
        delta = git("diff", "--no-ext-diff", "--no-textconv", "--raw", "--no-abbrev",
                    "--no-renames", main + "..." + oid).strip(b"\n")
        if delta and delta == change[-1]:
            return "squash"
        return "uncertain"
    return "open"


def references():
    heads, remote = {}, {}
    for line in git("for-each-ref", "--format=%(refname) %(objectname) %(committerdate:unix)",
                    "refs/heads", "refs/remotes/origin").decode().splitlines():
        ref, oid, stamp = line.split()
        if ref.startswith("refs/heads/"):
            heads[ref[11:]] = (sha(oid), int(stamp))
        elif ref != "refs/remotes/origin/HEAD":
            remote[ref[len("refs/remotes/origin/"):]] = sha(oid)
    return heads, remote


def inventory():
    heads, remote = references()
    main, updated = heads.pop("main")
    changes = history(main)
    trees, detached = worktrees()
    ancestors = set(git("for-each-ref", "--merged=" + main, "--format=%(objectname)", "refs/heads")
                    .decode().splitlines())
    archived = {}
    for name, raw in blobs({name: main for name in changes}):
        oid, date, pr, _ = changes[name]
        task = valid(raw, name, True)
        archived[name] = dict(summary(task), sha=oid, updated=date, pr=pr, issue=task.get("issue"))
    tasks = {name: valid(raw, name, name in archived) for name, raw in
             blobs({k: v[0] for k, v in heads.items() if k in archived or BRANCH.fullmatch(k)})}
    rows, active = {}, {}
    ignored = 0
    for name, (oid, stamp) in heads.items():
        if name not in archived and not BRANCH.fullmatch(name):
            ignored += 1
            continue
        path, state, tree_head = trees.get(name, (None, "absent", None))
        require(not path or tree_head == oid)
        committed = tasks.get(name, {})
        task, modified = current_task(path, name, committed)
        kind = incorporation(main, oid, changes.get(name), oid in ancestors and name in archived)
        if kind in ("ancestor", "squash") and name in archived:
            archived[name].update(retained=kind, head=oid, tree=state)
            if state in ("clean", "absent"):
                continue
        behind, ahead = divergence(main, oid)
        if task and not committed and modified:
            stamp = max(stamp, modified)
        match = BRANCH.fullmatch(name)
        rows[name] = dict(summary(task or committed), issue=int(match[1]) if match else 0,
                          sha=oid, tracking=remote.get(name), updated=utc(stamp),
                          committed=committed.get("status", "unknown"), tree=state,
                          recordValid=bool(task), behind=behind, ahead=ahead, integration=kind,
                          overlaps=[])
        if task:
            active[name] = task
    for name, task in active.items():
        for other in active:
            if name < other:
                try:
                    no_overlap(task, [active[other]])
                except SystemExit:
                    rows[name]["overlaps"].append(other)
                    rows[other]["overlaps"].append(name)
    require(references()[0] == dict(heads, main=(main, updated)))
    return dict(main=dict(sha=main, updated=utc(updated), tracking=remote.get("main"),
                          tree=trees.get("main", (None, "absent"))[1]),
                archived=archived, work=rows, detached=detached, ignored=ignored)
