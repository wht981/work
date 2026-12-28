"""Track prior publication independently of prunable remote-tracking refs."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from dashboard.common import BRANCH, branch_name, require, sha
from dashboard.local import references
from sync import check_origin, common, config, current, state, TTL
from . import snapshot

ERRORS = (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError, SystemExit)


def directory():
    return snapshot.private(common() / "work-policy" / "branch-watch")


def marker(root, branch):
    return root / hashlib.sha256(branch_name(branch).encode()).hexdigest()


def remember(root, branch):
    item = marker(root, branch)
    if not os.path.lexists(item):
        item.mkdir(mode=0o700, exist_ok=True)
    require(item.is_dir() and not item.is_symlink())


def remember_tracking(names):
    root = directory()
    for branch in names:
        if BRANCH.fullmatch(branch):
            remember(root, branch)


def seen(root, branch, tracked):
    return (branch in tracked or os.path.lexists(marker(root, branch)) or
            (config(f"branch.{branch}.remote") == "origin" and
             config(f"branch.{branch}.merge") == "refs/heads/" + branch))


def check_publication(branch, remote, creating):
    # A literal URL or a single-branch clone may publish without ever updating
    # origin/<branch>. Do not lose evidence between push and the next scan.
    origin = snapshot.run("remote", "get-url", "--all", "origin").decode().splitlines()
    push = snapshot.run("remote", "get-url", "--push", "--all", "origin").decode().splitlines()
    if len(origin) != 1 or push != origin or remote != ("origin", origin[0]):
        raise SystemExit("Work Git: 请通过读写地址一致的 origin 推送，避免丢失同名跟踪记录")
    if not creating:
        remember(directory(), branch)
        return
    check_creation(branch)
    result = subprocess.run(["git", "config", "--get-all", "remote.origin.fetch"],
                            stdout=subprocess.PIPE, text=True)
    specs = [spec.removeprefix("+") for spec in result.stdout.splitlines()]
    full = "refs/heads/*:refs/remotes/origin/*"
    exact = f"refs/heads/{branch}:refs/remotes/origin/{branch}"
    # Push records only the first matching destination. A second matching
    # refspec cannot guarantee that the origin tracking ref will be created.
    if result.returncode or specs not in ([full], [exact]):
        raise SystemExit("Work Git: 无法确认同名跟踪映射，暂停首次推送。请核对 origin 的单分支或排除配置。")


def check_creation(branch):
    # old == zero in pre-push is the server's current view, including after prune.
    if seen(directory(), branch, references()[1]):
        raise SystemExit("Work Git: 远端同名分支已消失，禁止自动重建。运行 git work lifecycle archive --protect 核对。")


def remote_heads():
    store = common() / "work-policy"
    check_origin(store)
    output = subprocess.run(["git", "ls-remote", "--heads", "origin"], timeout=15, check=True,
                            env=dict(os.environ, GIT_TERMINAL_PROMPT="0", GCM_INTERACTIVE="never"),
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    refs = {}
    for line in output.stdout.decode().splitlines():
        oid, ref = line.split("\t")
        require(ref.startswith("refs/heads/") and ref[11:] not in refs)
        refs[ref[11:]] = sha(oid)
    check_origin(store)
    require(refs.get("main") == current(store))
    return refs


def read():
    try:
        path = common() / "work-policy" / "branch-watch" / "report.json"
        require(not path.parent.is_symlink() and not path.is_symlink())
        data = json.loads(path.read_text())
        require(isinstance(data, dict) and isinstance(data.get("branches"), dict)
                and isinstance(data.get("time"), (int, float)) and type(data.get("online")) is bool)
        return data
    except FileNotFoundError:
        return {}


def write(report):
    root = directory()
    with tempfile.NamedTemporaryFile(mode="w", dir=root, delete=False) as tmp:
        json.dump(report, tmp)
        tmp.flush()
        os.fsync(tmp.fileno())
    os.replace(tmp.name, root / "report.json")


def due(report):
    age = time.time() - report.get("time", 0)
    return not 0 <= age < (TTL if report.get("online") else 90)


def scan(background=False):
    # One lock per clone. No relay, policy publication or fetch lock during network I/O.
    root = directory()
    with (root / "scan.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if background and not due(read()):
            return
        heads, tracked = references()
        tasks = {b: v[0] for b, v in heads.items() if BRANCH.fullmatch(b)}
        if background and not tasks:
            return
        report = dict(time=time.time(), online=False, branches={})
        try:
            remote = remote_heads()
        except ERRORS:
            write(report)
            return report
        report["online"] = True
        pending = []
        for branch, head in tasks.items():
            if branch in remote:
                remember(root, branch)
                continue
            if seen(root, branch, tracked):
                remember(root, branch)
                report["branches"][branch] = dict(head=head, state="missing")
                pending.append(branch)
        # Persist the warning before doing expensive recovery tests.
        write(report)
        for branch in pending:
            row = report["branches"][branch]
            try:
                receipt = snapshot.save(common(), branch, row["head"])
                report["directory"] = str(snapshot.destination(common()))
                row.update(state="saved", **receipt)
            except ERRORS:
                row.update(state="unverified")
            write(report)
        return report


def notice(schedule=False):
    try:
        report = read()
        if schedule and due(report):
            store = common() / "work-policy"
            verified = state(store, current(store))
            if verified and not verified["failures"]:
                script = Path(__file__).resolve().parents[2] / "lifecycle.py"
                subprocess.Popen([sys.executable, "-EsB", str(script), "archive", "--background"],
                                 stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                 stderr=subprocess.DEVNULL, start_new_session=True)
        branch = snapshot.run("branch", "--show-current").decode().strip()
        rows = report.get("branches", {})
        if branch in rows or (branch == "main" and rows):
            scope = "当前分支" if branch in rows else f"{len(rows)} 条本地任务分支"
            return f"\nWork 上次发现{scope}远端缺失。暂停重建，保留工作树，运行 git work lifecycle archive --protect 复查。"
        if report and not report["online"]:
            return "\nWork 远端分支状态未知，保留现场，联网后运行 git work lifecycle archive --protect。"
        return ""
    except ERRORS:
        return "\nWork 分支核对失败，保留现场，请检查本地归档记录。"
