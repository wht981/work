"""One private state directory per selected group. No writes to source or preview refs."""
import fcntl
import hashlib
import json
import os
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path
import tempfile

from .repository import BRANCH, SHA, command, environment, local, require
from .validation import POLICY, STEPS, evidence_for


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


def incomplete(report, reason):
    result = dict(report, status="incomplete", pending=[reason])
    result.pop("preview", None)
    return result


def save(state, report):
    if report.get("status") == "passed" and not valid_pass(report):
        report = incomplete(report, "inconsistent check evidence")
    # Single atomic checkpoint. The checksum detects torn or edited output,
    # not impersonation. Only operate on a directory created by this operator.
    checksum = hashlib.sha256(serial(report)).hexdigest()
    atomic(state / "report.json", serial(dict(report, checksum=checksum)))
    return report


def valid_pass(report):
    """Check semantics before granting a preview, independently of the checksum."""
    candidates = report.get("candidates")
    checks = report.get("checks")
    evidence = report.get("evidence")
    tree = report.get("treeSha")
    if (not isinstance(candidates, list) or not candidates or report.get("pending") != []
            or not isinstance(checks, list) or not isinstance(evidence, list)
            or not valid_sha(tree) or report.get("trustedTree") != tree
            or not valid_sha(report.get("baseSha")) or not valid_sha(report.get("combinationSha"))):
        return False

    count = len(candidates)
    names = [f"merge-{i+1}" for i in range(count)] + ["architecture", *STEPS]
    if (len(checks) != len(names) or len(evidence) != len(names)
            or any(not isinstance(c, dict) or c.get("name") != name or c.get("status") != "passed"
                   for c, name in zip(checks, names))
            or evidence != [evidence_for(step) for step in checks]):
        return False

    left = report["baseSha"]
    seen = set()
    for candidate, step in zip(candidates, checks):
        if not isinstance(candidate, dict) or not valid_source(candidate):
            return False
        branch, sha = candidate.get("branch"), candidate.get("sha")
        if (not isinstance(branch, str) or not BRANCH.fullmatch(branch) or branch in seen
                or not valid_sha(sha) or step.get("branch") != branch or step.get("right") != sha
                or step.get("left") != left or step.get("paths") != []
                or not valid_sha(step.get("result"))):
            return False
        seen.add(branch)
        left = step["result"]
    return (left == report["combinationSha"]
            and checks[count].get("commit") == report["combinationSha"]
            and all(type(c.get("exitCode")) is int and c["exitCode"] == 0 for c in checks[count:])
            and all(c.get("tree") == tree for c in checks[count+1:]))


def valid_source(candidate):
    if candidate.get("source") == "local":
        return "pr" in candidate and candidate["pr"] is None
    pr = candidate.get("pr")
    return candidate.get("source") == "pr" and type(pr) is int and pr > 0


def valid_sha(value):
    return isinstance(value, str) and SHA.fullmatch(value) is not None and value != "0" * 40


def load(state):
    raw = (state / "report.json").read_bytes()
    report = json.loads(raw)
    checksum = report.pop("checksum", None)
    require(hashlib.sha256(serial(report)).hexdigest() == checksum,
            "报告损坏或被修改，请在新目录重跑")
    require(type(report.get("schemaVersion")) is int and report["schemaVersion"] == 1, "报告版本不符")
    if report["status"] == "passed":
        if any(isinstance(c, dict) and str(c.get("name")).startswith("merge-") and "result" not in c
               for c in report["checks"]):
            return incomplete(report, "missing merge result, rerun required")
        require(valid_pass(report), "报告不完整")
    return report


def stale(report):
    return dict({k: v for k, v in report.items() if k != "preview"},
                status="stale", invalidatedAt=now())
