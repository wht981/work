"""One-shot return of an explicitly released linked worktree. Never delete its files."""
import fcntl
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import time

from dashboard.common import branch_name, decode, read_file, require, sha
from dashboard.sources import api
from lifecycle import record
import relay
import sync
from . import preview, snapshot

GRACE = 15 * 60
EXPIRY = 7 * 86400


def trusted():
    root = sync.common()
    store = root / "work-policy"
    version = sync.current(store)
    require(Path(__file__).resolve().parents[4] == store / version)
    sync.verify_installation(store, version)
    # Shell aliases set GIT_DIR in linked checkouts. Rediscover the caller
    # without those overrides and require the exact same registration.
    here = str(Path.cwd())
    require(root.name == ".git" and git("rev-parse", "--show-toplevel") == here)
    require(git("rev-parse", "--absolute-git-dir") ==
            git("-C", here, "rev-parse", "--absolute-git-dir"))
    require(Path(git("-C", here, "rev-parse", "--path-format=absolute",
                     "--git-common-dir")).resolve() == root)
    return root


def git(*args):
    return preview.git(*args).decode().strip()


def stamp(path):
    info = path.lstat()
    require(info.st_uid == os.getuid() and not stat.S_ISLNK(info.st_mode))
    return [info.st_dev, info.st_ino]


def workspace(root, path, branch, head, *, registered=None):
    require(path.is_absolute() and path.resolve() == path and path != root.parent)
    require((path / ".git").is_file() and git("-C", str(path), "rev-parse", "--show-toplevel") == str(path))
    require(git("-C", str(path), "symbolic-ref", "HEAD") == "refs/heads/" + branch)
    require(git("-C", str(path), "rev-parse", "HEAD") == head)
    admin = Path(git("-C", str(path), "rev-parse", "--absolute-git-dir"))
    require(admin.parent == root / "worktrees" and admin.resolve() == admin)
    require((admin / "gitdir").read_text().strip() == str((registered or path) / ".git"))
    for flag in ("locked", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_LOG",
                 "rebase-apply", "rebase-merge", "sequencer", "modules", "index.lock", "HEAD.lock"):
        require(not os.path.lexists(admin / flag))
    require(not any(preview.status(path).values()))
    flags = preview.git("-C", str(path), "ls-files", "-v", "--stage", "-z")
    require(flags and all(s.startswith((b"H 100644 ", b"H 100755 ", b"H 120000 "))
                          for s in flags.split(b"\0") if s))
    return dict(root=stamp(root), path=str(path), folder=stamp(path), admin=str(admin),
                directory=stamp(admin), link=stamp(path / ".git"), branch=branch, head=head)


def route(branch):
    issue = branch_name(branch).split("/")[1].split("-")[0]
    with relay.ledger() as data:
        entry = data["routes"][issue]
        require(entry["branch"] == branch and entry["thread"])
        generation = sum(1 for r in data.get("handoffs", []) if str(r["issue"]) == issue)
        return entry["thread"], preview.digest([entry, generation])


def folder(root):
    return snapshot.private(root / "work-policy" / "returned")


def write(path, data):
    with tempfile.NamedTemporaryFile("w", dir=path.parent, delete=False) as f:
        json.dump(data, f)
        f.flush()
        os.fsync(f.fileno())
    os.replace(f.name, path)


def lock(directory):
    fd = os.open(directory / "lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    stream = os.fdopen(fd, "r+")
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BaseException:
        stream.close()
        raise
    return stream


def release(expected, cancel=False):
    root = trusted()
    name = branch_name(git("branch", "--show-current"))
    directory = folder(root)
    with lock(directory):
        owner, binding = route(name)
        require(owner == relay.identity())
        ticket = directory / (preview.digest(name) + ".json")
        if cancel:
            data = decode(read_file(ticket))
            require(data["branch"] == name and data["head"] == sha(expected))
            ticket.unlink()
            return "已撤销"
        require(not os.path.lexists(ticket))
        info = workspace(root, Path.cwd(), name, sha(expected))
        task = preview.valid(preview.git("show", expected + ":" + record(name)), name, archived=True)
        require(task.get("status") == "ready")
        write(ticket, dict(**info, binding=binding, released=int(time.time())))
        return "已交还，继续工作前须先撤销"


def idle(path, admin):
    # Any warning, unknown cwd, incomplete output or missing utility is a veto.
    result = subprocess.run(["lsof", "-nP", "-F0pn", "-u", str(os.getuid())],
                            capture_output=True, timeout=40, check=True)
    require(not result.stderr and result.stdout.startswith(b"p") and b"\0n/" in result.stdout)
    roots = [os.fsencode(path), os.fsencode(admin)]
    for item in result.stdout.split(b"\0"):
        item = item.lstrip(b"\n")
        if item.startswith(b"n"):
            require(not any(item[1:] == p or item[1:].startswith(p + b"/") for p in roots))


def online(root, data):
    branch, head = data["branch"], data["head"]
    result = preview.preview([branch], online=True)
    require(result["online"] and result["main"] == sync.current(root / "work-policy"))
    row, = result["rows"]
    require(row["delivery"] in ("squash", "merged") and not row["reasons"] and len(row["worktrees"]) == 1)
    require(row["original"] == row["remote"] == row["head"] == head and not row["localOnly"])
    issue = api("issues/" + str(row["issue"]))
    require(issue["state"] == "closed" and issue["state_reason"] == "completed" and not issue.get("pull_request"))
    require(not api("pulls?state=open&head=wht981:" + branch))
    return [row["pr"], row["landed"], row["main"]]


def check(root, ticket, data):
    path = Path(data["path"])
    branch, head = branch_name(data["branch"]), sha(data["head"])
    require(ticket.name == preview.digest(branch) + ".json" and decode(read_file(ticket)) == data)
    require(route(branch)[1] == data["binding"])
    require(GRACE <= time.time() - data["released"] < EXPIRY)
    actual = workspace(root, path, branch, head)
    require(all(data[k] == v for k, v in actual.items()))
    idle(path, data["admin"])


def park(root, ticket, data, receipt):
    # Consume before the first mutation. Keep a complete copy even of files created
    # between the last status/read and rename. Git only removes a missing path.
    path = Path(data["path"])
    admin = Path(data["admin"])
    archive = snapshot.private(snapshot.destination(root) / "checkouts")
    require(path.stat().st_dev == archive.stat().st_dev)
    hold = Path(tempfile.mkdtemp(dir=archive))
    stage, saved = hold / "stage", hold / "files"
    journal = hold / "record.json"
    write(journal, dict(**data, **receipt, state="pending"))
    check(root, ticket, data)
    ticket.rename(hold / "consumed.json")
    try:
        git("worktree", "move", str(path), str(stage))
        require(not os.path.lexists(path))
        post = workspace(root, stage, data["branch"], data["head"])
        require(post["directory"] == data["directory"] and post["folder"] == data["folder"])
        idle(stage, data["admin"])
        require(route(data["branch"])[1] == data["binding"])
        stage.rename(saved)
        # A writer may close before lsof reports it. Check the moved bytes and
        # index again while the registration still identifies the staging name.
        final = workspace(root, saved, data["branch"], data["head"], registered=stage)
        require(final == dict(post, path=str(saved)))
        require(not os.path.lexists(path) and not os.path.lexists(stage))
        git("worktree", "remove", str(stage))
    except BaseException:
        # Only undo our own move while the registration still points at stage.
        if (not os.path.lexists(path) and (admin / "gitdir").is_file()
                and (admin / "gitdir").read_text().strip() == str(stage / ".git")):
            if saved.exists() and not os.path.lexists(stage):
                saved.rename(stage)
            if stage.exists() and stamp(stage) == data["folder"]:
                git("worktree", "move", str(stage), str(path))
        raise
    require(not os.path.lexists(admin) and not os.path.lexists(path))
    # Do not leave a live pointer to a worktree ID that Git might reuse.
    (saved / ".git").rename(hold / "original-dotgit")
    require(git("rev-parse", "refs/heads/" + data["branch"]) == data["head"])
    write(journal, dict(**data, **receipt, state="retired"))
    return str(journal)


def collect():
    root = trusted()
    require(Path.cwd() == root.parent and git("branch", "--show-current") == "main")
    directory = folder(root)
    outcomes = {}
    with lock(directory):
        for ticket in sorted(directory.glob("*.json")):
            try:
                data = decode(read_file(ticket))
                check(root, ticket, data)
                proof = online(root, data)
                receipt = snapshot.save(root, data["branch"], data["head"])
                require(online(root, data) == proof)
                outcomes[ticket.stem] = park(root, ticket, data, dict(**receipt, proof=proof))
            except preview.ERRORS:
                outcomes[ticket.stem] = "保留，核查交还记录及现场"
    return outcomes


def background():
    # The branch watcher is already detached, network-verified and rate limited.
    root = sync.common()
    pending = root / "work-policy" / "returned"
    if not pending.is_dir() or not any(pending.glob("*.json")):
        return
    if Path.cwd() == root.parent:
        collect()
        return
    # A prompt in a different linked checkout can win the shared scan lock.
    # Dispatch only the installed main entry, with repository overrides removed.
    trusted()
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    subprocess.run(["git", "work", "lifecycle", "archive", "--collect"],
                   cwd=root.parent, env=env, check=True, stdin=subprocess.DEVNULL)
