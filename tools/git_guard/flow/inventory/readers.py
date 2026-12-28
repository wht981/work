"""Observe local Git and optional live origin. Never fetch objects, refresh the index or store a cursor."""
from collections import defaultdict
from hashlib import sha256
from pathlib import Path
import os
import subprocess

from dashboard.common import REPO, epoch, require, sha, utc
from dashboard.local import git, references
from dashboard.sources import api

ERRORS = (ValueError, TypeError, KeyError, AttributeError, OSError, subprocess.SubprocessError)


def upstreams():
    raw = git("for-each-ref", "--format=%(refname)%00%(upstream)", "refs/heads")
    # Avoid ambiguous short names when a branch and a tag have identical names.
    result = {}
    for line in raw.decode().splitlines():
        short, up = line.split("\0")
        if up:
            result[short.removeprefix("refs/heads/")] = up
    return result


def tree_index():
    rows = {}
    for entry in git("worktree", "list", "--porcelain", "-z").strip(b"\0").split(b"\0\0"):
        fields = dict(item.partition(b" ")[::2] for item in entry.split(b"\0"))
        path = Path(os.fsdecode(fields[b"worktree"]))
        key = fields.get(b"branch", b"").decode().removeprefix("refs/heads/")
        token = sha256(os.fsencode(path)).hexdigest()[:16]
        key = key or ":detached:" + token
        require(key not in rows)
        oid = fields.get(b"HEAD", b"").decode()
        rows[key] = (path, dict(id=token, head=sha(oid) if oid else None,
                                 locked=b"locked" in fields, prunable=b"prunable" in fields))
    return rows


def inspect_tree(path, info):
    result = dict(info, state="unknown", ignored=None, untracked=None, operation=None, modified=None, signature=None)
    try:
        require((path / ".git").exists() and not info["prunable"])
        def here(*args):
            return git("-C", str(path), *args)
        require(here("rev-parse", "HEAD").decode().strip() == info["head"])
        events = here("status", "--porcelain=v1", "-z", "--no-renames", "--ignored=matching",
                      "--untracked-files=all", "--ignore-submodules=none").split(b"\0")
        ops = ("MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-apply", "rebase-merge", "BISECT_LOG")
        markers = here("rev-parse", *(word for op in ops for word in ("--git-path", op))).splitlines()
        require(len(markers) == len(ops))
        pending = [op for op, marker in zip(ops, markers) if (path / os.fsdecode(marker)).exists()]
        # Do not emit local paths, ignored contents or filenames. Distinguish
        # changes while the tree stays dirty, without hashing personal files.
        signature = sha256()
        latest = 0
        for event in events:
            if not event:
                continue
            signature.update(event + b"\0")
            if event.startswith(b"!! "):
                continue
            try:
                entry = (path / os.fsdecode(event[3:])).lstat()
            except FileNotFoundError:
                continue
            latest = max(latest, entry.st_mtime_ns)
            signature.update(f"{entry.st_size}:{entry.st_mtime_ns}".encode())
        result.update(signature=signature.hexdigest(), modified=utc(latest / 1e9) if latest else None,
                      state="dirty" if any(e and not e.startswith(b"!! ") for e in events) else "clean",
                      untracked=sum(e.startswith(b"?? ") for e in events),
                      ignored=any(e.startswith(b"!! ") for e in events), operation=pending)
    except ERRORS:
        pass
    return result


def origin():
    url = git("remote", "get-url", "origin").decode().strip()
    require(url in {f"https://github.com/{REPO}.git", f"git@github.com:{REPO}.git"})
    result = {}
    for line in git("ls-remote", "--heads", "origin").decode().splitlines():
        oid, ref = line.split("\t")
        require(ref.startswith("refs/heads/") and ref[11:] not in result)
        result[ref[11:]] = sha(oid)
    require("main" in result)
    return result


def open_prs():
    result = defaultdict(list)
    seen = set()
    for page in range(1, 51):
        batch = api(f"pulls?state=open&per_page=100&page={page}")
        require(isinstance(batch, list))
        for item in batch:
            number, head, base = item["number"], item["head"], item["base"]
            require(type(number) is int and number > 0 and number not in seen and item["state"] == "open"
                    and base["repo"]["full_name"] == REPO and type(item["draft"]) is bool)
            seen.add(number)
            epoch(item["updated_at"])
            same = (head["repo"] or {}).get("full_name") == REPO
            key = head["ref"] if same else ":external:" + str(number)
            result[key].append(dict(number=number, head=sha(head["sha"]), base=sha(base["sha"]),
                                    target=base["ref"], draft=item["draft"], external=not same,
                                    updated=item["updated_at"]))
        if len(batch) < 100:
            return dict(result)
    raise ValueError("truncated")


def probe(fn, enabled):
    if enabled:
        try:
            return fn(), "live"
        except ERRORS:
            return {}, "unknown"
    return {}, "offline"


def start(online):
    heads, cached = references()
    up = upstreams()
    trees = tree_index()
    tips, status = probe(origin, online)
    prs, source = probe(open_prs, online)
    return heads, cached, up, trees, tips, status, prs, source
