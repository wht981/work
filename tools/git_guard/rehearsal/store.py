"""One private state directory per selected group. No writes to source or preview refs."""
import fcntl
import hashlib
import json
import os
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path
import tempfile

from .repository import local, require, command, environment
from .validation import POLICY, STEPS


def now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")


def fingerprint():
    digest = hashlib.sha256(local("--version").encode())
    for root in (POLICY, Path(__file__).parent):
        for path in sorted(root.glob("*.py")):
            digest.update(path.read_bytes())
    return digest.hexdigest()


def serial(data):
    return (json.dumps(data, ensure_ascii=False, indent=2) + "\n").encode()


def atomic(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    os.replace(f.name, path)


def outside(path):
    path = path.resolve()
    data = command(["git", "worktree", "list", "--porcelain", "-z"],
                   env=environment("/var/empty"), check=True)
    for line in os.fsdecode(data.stdout).split("\0"):
        if line.startswith("worktree "):
            require(not path.is_relative_to(Path(line[9:]).resolve()), "目录须在所有工作树外")
    common = Path(local("rev-parse", "--git-common-dir")).resolve()
    require(not path.is_relative_to(common), "不能写入 Git 公共目录")


@contextmanager
def locked(state, create=False):
    outside(state)
    marker = state / ".rehearsal"
    if create and not state.exists():
        state.mkdir(mode=0o700)
        atomic(marker, str(Path(local("rev-parse", "--git-common-dir")).resolve()).encode())
    require(not state.is_symlink() and state.stat().st_uid == os.getuid()
            and not state.stat().st_mode & 0o077 and not marker.is_symlink()
            and marker.read_text() == str(Path(local("rev-parse", "--git-common-dir")).resolve()),
            "需要本仓库独占的私有预演目录")
    with marker.open("rb") as stream:
        fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def save(state, report):
    # Single atomic checkpoint. The checksum detects torn or edited output,
    # not impersonation. Only operate on a directory created by this operator.
    checksum = hashlib.sha256(serial(report)).hexdigest()
    atomic(state / "report.json", serial(dict(report, checksum=checksum)))
    return report


def valid_pass(report):
    required = {"architecture", *STEPS}
    required.update(f"merge-{i+1}" for i in range(len(report["candidates"])))
    checks = report["checks"]
    return (report["candidates"] and not report["pending"] and report.get("treeSha")
            and report.get("trustedTree") == report["treeSha"]
            and len(checks) == len(required) and {c["name"] for c in checks} == required
            and len(report["evidence"]) == len(checks)
            and all(c["status"] == "passed" for c in checks)
            and all(isinstance(e, str) and e.strip() for e in report["evidence"]))


def load(state):
    raw = (state / "report.json").read_bytes()
    report = json.loads(raw)
    checksum = report.pop("checksum", None)
    require(hashlib.sha256(serial(report)).hexdigest() == checksum,
            "报告损坏或被修改，请在新目录重跑")
    require(report["schemaVersion"] == 1 and (report["status"] != "passed" or valid_pass(report)),
            "报告不完整")
    return report


def stale(report):
    return dict({k: v for k, v in report.items() if k != "preview"},
                status="stale", invalidatedAt=now())
