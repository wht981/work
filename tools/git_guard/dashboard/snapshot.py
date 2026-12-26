"""Private, optional local snapshots. Store projections only, never raw inputs."""
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

from . import sources
from .board import changes, compose
from .common import decode, read_file, require, utc
from .local import git, inventory
from .report import parse_report


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True).encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


@contextmanager
def cache(directory):
    if not directory:
        yield {}
        return
    root = Path(directory).expanduser()
    common = Path(git("rev-parse", "--git-common-dir").decode().strip()).resolve()
    target = root.resolve()
    require(not root.is_symlink() and not target.is_relative_to(common))
    for entry in git("worktree", "list", "--porcelain", "-z").split(b"\0"):
        if entry.startswith(b"worktree "):
            require(not target.is_relative_to(Path(os.fsdecode(entry[9:])).resolve()))
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    require(root.is_dir() and root.stat().st_uid == os.getuid() and not root.stat().st_mode & 0o077)
    path = root / ("dashboard-v1-" + digest(os.fsencode(common)) + ".json")
    fd = os.open(root, os.O_RDONLY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        require(not path.is_symlink())
        state = {}
        if path.exists():
            require(path.stat().st_uid == os.getuid() and not path.stat().st_mode & 0o077)
            stored = decode(read_file(path, 32 << 20))
            state = stored["state"]
            require(stored["checksum"] == digest(encode(state)))
        yield state
        raw = encode(dict(state=state, checksum=digest(encode(state))))
        require(len(raw) <= 32 << 20)
        with tempfile.NamedTemporaryFile(dir=root, delete=False) as stream:
            try:
                stream.write(raw)
                stream.flush()
                os.fsync(stream.fileno())
                os.replace(stream.name, path)
            finally:
                Path(stream.name).unlink(missing_ok=True)
    finally:
        os.close(fd)


FAILURES = (OSError, ValueError, TypeError, KeyError, IndexError, AttributeError, OverflowError,
            subprocess.SubprocessError, RecursionError)


def collect(state, opts):
    readers = dict(git=inventory, relay=sources.relay, issues=sources.issues if opts.online else None,
                   prs=sources.pulls if opts.online else None,
                   report=(lambda: parse_report(read_file(opts.report))) if opts.report else None)
    meta, live, data = {}, set(), {}
    for key, reader in readers.items():
        reason = "未指定" if key == "report" else "离线"
        if reader:
            try:
                value = reader()
                if key == "report" and opts.trust_report and opts.trust_report != value["digest"]:
                    raise ValueError("report digest mismatch")
                state[key] = dict(at=utc(time.time()), value=value)
                live.add(key)
                reason = "已读取"
            except FAILURES:
                reason = "读取失败、格式或摘要无效"
        if key in state:
            data[key] = state[key]["value"]
        status = "current" if key in live else "stale" if key in data else "unknown"
        meta[key] = dict(state=status, reason=reason, asOf=state.get(key, {}).get("at"))
    now = int(time.time())
    board = compose(data, live, now, opts)
    result = dict(asOf=utc(now), sources=meta)
    if opts.delta:
        cursor = state.get("cursor", {})
        result.update(initial=not bool(cursor), changes=changes(cursor, board))
        state["cursor"] = board
    else:
        result.update(board)
    return result
