"""Inspect one task from its worktree. No fetch, index updates or remote writes."""
import os
from pathlib import Path
import subprocess
import tempfile

from dashboard.common import decode, read_file, require, sha
from dashboard.local import git
from dashboard.sources import api
from flow.evidence import ERRORS, policy
from flow.risk import classify
from guard import check_branch
from issues import REPO, number, status
from lifecycle import record, schema
import relay


def isolated(root):
    # No inherited Git repository, index, templates, hooks, accounts or network.
    (root / "empty").mkdir()
    return dict(PATH=os.environ["PATH"], HOME=str(root), TMPDIR=str(root),
                GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
                GIT_TEMPLATE_DIR=str(root / "empty"), GIT_ALLOW_PROTOCOL="file",
                GIT_TERMINAL_PROMPT="0", GIT_NO_LAZY_FETCH="1", LC_ALL="C",
                GIT_AUTHOR_NAME="fixture", GIT_COMMITTER_NAME="fixture",
                GIT_AUTHOR_EMAIL="fixture@example.invalid", GIT_COMMITTER_EMAIL="fixture@example.invalid")


def conflict(head, main):
    """Run merge-tree with a throwaway object store. Never write a tree in the source."""
    try:
        objects = Path(os.fsdecode(git("rev-parse", "--git-path", "objects")).strip()).resolve()
        require(objects.is_dir() and os.pathsep not in str(objects))
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            env = isolated(root)
            env["GIT_ALTERNATE_OBJECT_DIRECTORIES"] = str(objects)
            def run(*args):
                return subprocess.run(["git", *args], cwd=root, env=env, capture_output=True, timeout=30)
            run("init", "-q", "--bare", "--initial-branch=main").check_returncode()
            merged = run("merge-tree", "--write-tree", "--name-only", "-z", head, main)
            tree, sep, names = merged.stdout.partition(b"\0")
            require(sep and sha(tree.decode()))
            if merged.returncode == 0:
                return {"state": "clean", "tree": tree.decode()}
            if merged.returncode == 1:
                paths = names.split(b"\0\0", 1)[0].split(b"\0")
                require(paths and all(paths))
                return {"state": "conflict", "paths": [os.fsdecode(p) for p in paths]}
    except ERRORS:
        pass
    return {"state": "unknown"}


def tip(ref):
    # for-each-ref also matches descendants. Only accept the exact reference.
    rows = git("for-each-ref", "--format=%(refname) %(objectname)", ref).decode().splitlines()
    return next((sha(r.split()[1]) for r in rows if r.startswith(ref + " ")), None)


def compare(head, remote, confirmed):
    if not remote:
        return {"state": "no-remote" if confirmed else "unknown"}
    try:
        ahead, behind = map(int, git("rev-list", "--left-right", "--count", head + "..." + remote).split())
        state = ("diverged" if ahead and behind else "local-only" if ahead else
                 "remote-ahead" if behind else "backed-up")
        return dict(state=state, ahead=ahead, behind=behind)
    except ERRORS:
        return {"state": "unknown"}


def refs(branch, online):
    cached = {"main": tip("refs/remotes/origin/main"), "head": tip("refs/remotes/origin/" + branch)}
    if not online:
        return dict(cached, source="tracking")
    try:
        allowed = {f"https://github.com/{REPO}.git", f"git@github.com:{REPO}.git"}
        for flags in ([], ["--push"]):
            require(git("remote", "get-url", "--all", *flags, "origin").decode().strip() in allowed)
        main = api("git/ref/heads/main")
        require(main["ref"] == "refs/heads/main" and main["object"]["type"] == "commit")
        candidates = api("git/matching-refs/heads/" + branch)
        require(isinstance(candidates, list) and len(candidates) < 100)
        matching = [r for r in candidates if r["ref"] == "refs/heads/" + branch]
        require(len(matching) <= 1 and (not matching or matching[0]["object"]["type"] == "commit"))
        return dict(source="github", main=sha(main["object"]["sha"]),
                    head=sha(matching[0]["object"]["sha"]) if matching else None)
    except ERRORS:
        return dict(source="unknown", main=None, head=None, tracking=cached)


def changes(base, head):
    return [os.fsdecode(p) for p in git("diff", "--no-renames", "--no-ext-diff",
            "--no-textconv", "--name-only", "-z", base, head, "--").split(b"\0") if p]


def lineage(head, main, task):
    common = sha(git("merge-base", head, main).decode().strip())
    local, upstream = changes(common, head), changes(common, main)
    basis = task["base"]
    checks = {rev: git("merge-base", rev, basis).decode().strip() == rev for rev in task["depends"]}
    valid = git("merge-base", basis, common).decode().strip() == basis and all(checks.values())
    # The task may already have incorporated some main commits. Keep the full
    # baseline delta visible even after the two tips have been synchronized.
    since = changes(basis, main)
    details = {}
    for path in since:
        raw = git("diff", "--no-ext-diff", "--no-textconv", "--no-renames", "-U5",
                  basis, main, "--", ":(literal)" + path)
        header, _, body = raw.partition(b"\n@@ ")
        safe = body and len(raw) < 2000000 and not any(
            b" mode " in line and line not in (b"new file mode 100644", b"deleted file mode 100644")
            for line in header.splitlines())
        details[path] = raw.decode() if safe else None
    sync = compare(head, main, True)
    sync["state"] = {"diverged": "both-changed", "local-only": "ahead", "remote-ahead": "behind",
                     "backed-up": "aligned"}.get(sync["state"], "unknown")
    return dict(common=common, task_paths=local, upstream_paths=upstream,
                overlap=sorted(set(local) & set(upstream)), since_start=since,
                risk=classify(details) if details else None, dependencies=checks, valid=valid,
                sync=sync, merge=conflict(head, main))


def handoff(branch, head):
    # Read the atomic ledger snapshot, never echo thread ids, notes or authorization text.
    try:
        ledger = decode(read_file(relay.location() / "ledger.json"))
        require(ledger["v"] == 1)
        route = ledger["routes"].get(str(number(branch)), {})
        pending = {}
        for name, case in ledger["cases"].items():
            if branch not in (case["source"], case["target"]):
                if number(case["target"]) != number(branch) or relay.closed(case):
                    continue
                pending[name] = dict(state="other-branch", level=case["level"], target=None)
                continue
            target = head if case["target"] == branch else tip("refs/heads/" + case["target"])
            action = relay.state(case, target) if target else "unknown"
            if action not in ("pass", "agree"):
                pending[name] = dict(state=action, level=case["level"], target=target)
        return dict(bound=bool(route.get("thread")) and route["branch"] == branch, pending=pending)
    except ERRORS:
        return dict(bound=None, pending=None)


def pin():
    require(not git("rev-parse", "--show-prefix").strip())
    branch = git("branch", "--show-current").decode().strip()
    check_branch(branch)
    head = sha(git("rev-parse", "HEAD").decode().strip())
    main = tip("refs/heads/main")
    require(main)
    path = Path(record(branch))
    require(path.resolve() == Path.cwd() / path)
    task = decode(read_file(path))
    schema(task, branch)
    dirty = bool(git("status", "--porcelain", "-z", "--untracked-files=all"))
    operations = [op for op in ("MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-apply",
                  "rebase-merge", "sequencer", "BISECT_LOG")
                  if Path(os.fsdecode(git("rev-parse", "--git-path", op)).strip()).exists()]
    return task, head, main, dirty, operations


def blockers(task, dirty, ops, link, claim, impact, remote, main, version, backup):
    reasons = []
    if dirty or ops:
        reasons.append("工作树有改动或操作未完成")
    if task["status"] != "ready":
        reasons.append("任务尚未交接")
    if not link["bound"] or link["pending"] != {}:
        reasons.append("核对归属和未决反馈")
    if (not claim or claim["blocked"] != 0 or claim["state"] != "open"
            or claim["status"] not in ("in-progress", "in-review", "acceptance")):
        reasons.append("工单或阻塞状态待核对")
    if not impact["valid"] or impact["merge"]["state"] != "clean":
        reasons.append("核对依赖、历史与冲突")
    if impact.get("sync", {}).get("behind") != 0:
        reasons.append("先核对主线影响，获准同步后按新提交复验")
    if remote["source"] != "github" or main != remote["main"] or main != version:
        reasons.append("主线与规范版本待核对")
    if backup["state"] not in ("no-remote", "local-only", "backed-up"):
        reasons.append("不能确认同名远端可快进")
    return reasons


def inspect(online=False):
    task, head, main, dirty, ops = snapshot = pin()
    branch, issue = task["branch"], task["issue"]
    remote = refs(branch, online)
    version = policy()
    backup = compare(head, remote["head"], remote["source"] == "github")
    if remote["source"] == "tracking":
        backup = dict(state="unknown", tracking=backup)
    claim = None
    if online and remote["source"] == "github":
        try:
            item = api("issues/" + str(issue))
            require(item["number"] == issue and "pull_request" not in item)
            claim = dict(state=item["state"], status=status(item),
                         blocked=item["issue_dependencies_summary"]["blocked_by"])
        except (SystemExit, *ERRORS):
            pass
    try:
        impact = lineage(head, main, task)
    except ERRORS:
        impact = {"valid": False, "merge": {"state": "unknown"}}
    link = handoff(branch, head)
    require(snapshot == pin() and link == handoff(branch, head))
    return dict(mode="preview-only", branch=branch, issue=issue, owner=task["owner"], status=task["status"],
                task=record(branch), next=task.get("next"), head=head, base=task["base"], main=main,
                policy=version, dirty=dirty, operations=ops, remote=remote, backup=backup,
                claim=claim, relay=link, impact=impact,
                attention=blockers(task, dirty, ops, link, claim, impact, remote, main, version, backup),
                authorization="未核销授权。同步、备份必须另核当前归属、主线、候选、动作与本人原话。",
                recovery="保留原 HEAD 和工作树，核对任务记录及未决反馈。失联先只读核对同名远端，禁止直接重发。")
