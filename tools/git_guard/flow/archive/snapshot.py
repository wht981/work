"""Preserve a committed tip without switching, copying or removing any checkout."""
import hashlib
import os
from pathlib import Path
import select
import stat
import subprocess
import tempfile

from dashboard.common import branch_name, require, sha


def run(*args, cwd=None, data=None):
    env = dict(os.environ, GIT_TERMINAL_PROMPT="0", GIT_NO_REPLACE_OBJECTS="1",
               GIT_NO_LAZY_FETCH="1", GIT_OPTIONAL_LOCKS="0")
    if cwd is not None:
        # Git hooks and linked checkouts may export the caller's object database.
        for key in subprocess.check_output(["git", "rev-parse", "--local-env-vars"], text=True).split():
            env.pop(key, None)
        env.pop("GIT_DIR", None)
        env.pop("GIT_WORK_TREE", None)
    return subprocess.run(["git", *args], cwd=cwd, input=data or b"", stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, env=env, timeout=90, check=True).stdout


def private(path):
    path.mkdir(mode=0o700, exist_ok=True)
    st = path.lstat()
    require(stat.S_ISDIR(st.st_mode) and st.st_uid == os.getuid() and not st.st_mode & 0o077)
    return path


def destination(common):
    home = Path.home().resolve()
    directory = private(home / ".work-archives")
    # No backups under a tracked directory, including in a different checkout.
    require(not any((p / ".git").exists() for p in (directory, *directory.parents)))
    return private(directory / hashlib.sha256(os.fsencode(common)).hexdigest())


def digest(path):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid())
    value = hashlib.sha256()
    with path.open("rb") as src:
        for block in iter(lambda: src.read(1024 * 1024), b""):
            value.update(block)
    return value.hexdigest()


def restore_test(bundle, ref, head):
    # A standalone bundle must restore the exact commit and tree without alternates.
    with tempfile.TemporaryDirectory(dir=bundle.parent) as work:
        run("init", "--bare", "--quiet", "--template=", cwd=work)
        require(run("bundle", "list-heads", str(bundle), cwd=work).decode().splitlines()
                == [head + " " + ref])
        run("bundle", "verify", str(bundle), cwd=work)
        run("fetch", "--quiet", "--no-tags", str(bundle), ref + ":refs/heads/restored", cwd=work)
        require(run("rev-parse", "refs/heads/restored", cwd=work).decode().strip() == head)
        require(run("rev-parse", "refs/heads/restored^{tree}", cwd=work) ==
                run("rev-parse", head + "^{tree}"))
        run("fsck", "--full", "--no-reflogs", cwd=work)


def pin(ref, anchor, head, action):
    # for-each-ref omits dangling symbolic refs. After prepare the ref locks
    # protect this second check until commit. EOF aborts unfinished transactions.
    with subprocess.Popen(["git", "update-ref", "--no-deref", "--stdin"], bufsize=0,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as txn:
        try:
            txn.stdin.write(f"start\nverify {ref} {head}\n{action} {anchor} {head}\nprepare\n".encode())
            for phase in (b"start", b"prepare"):
                require(select.select([txn.stdout], [], [], 30)[0])
                require(txn.stdout.readline() == phase + b": ok\n")
            for name in (ref, anchor):
                result = subprocess.run(["git", "symbolic-ref", "--no-recurse", "-q", name],
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10)
                require(result.returncode == 1 and not result.stderr)
            require(txn.communicate(b"commit\n", timeout=30)[0] == b"commit: ok\n")
            require(txn.returncode == 0)
        except subprocess.TimeoutExpired:
            txn.kill()
            raise


def save(common, branch, head):
    ref = "refs/heads/" + branch_name(branch)
    anchor = "refs/archive/work/" + branch + "/" + sha(head)
    root = destination(common)
    name = hashlib.sha256(branch.encode()).hexdigest() + "-" + head + ".bundle"
    bundle = root / name
    if os.path.lexists(bundle):
        checksum = digest(bundle)
        restore_test(bundle, ref, head)
    else:
        with tempfile.TemporaryDirectory(dir=root) as tmp:
            candidate = Path(tmp) / "snapshot.bundle"
            run("bundle", "create", str(candidate), ref)
            candidate.chmod(0o600)
            restore_test(candidate, ref, head)
            checksum = digest(candidate)
            # Publish without replacing another worker's result, even after interruption.
            os.link(candidate, bundle)
    require(digest(bundle) == checksum)
    existing = run("for-each-ref", "--format=%(refname) %(objectname) %(symref)", anchor)
    require(not existing or existing.decode().splitlines() == [anchor + " " + head + " "])
    action = "verify" if existing else "create"
    # Bind both refs in one transaction. Never advance a branch or an old anchor.
    pin(ref, anchor, head, action)
    return dict(bundle=name, sha256=checksum, anchor=anchor)
