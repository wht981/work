"""Single-use scope receipts. Never performs a push, creates a PR or merges."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import tempfile
import time
import unicodedata

from dashboard.common import decode, read_file, run
from dashboard.sources import api
from guard import ancestor, check_branch, require, value
from issues import REPO, available, number, status
from lifecycle import SHA, dependencies, load_record, schema
import relay
from .evidence import policy, remote


def match(entry, request, now):
    return (entry["state"] == "recorded" and entry["scope"] == request
            and entry["created"] <= now < entry["expires"])


def apply(entries, op, key, scope, now, expires=None, reference=None):
    if op == "record":
        require(key not in entries, "编号已用，禁止重放")
        require(expires and expires > now and reference and reference.strip(), "缺少有效期或本人的明确授权依据")
        reference = unicodedata.normalize("NFKC", reference).strip().casefold()
        require(re.fullmatch(r"[a-z0-9][a-z0-9._:/-]{2,159}", reference), "需要可追溯的本人消息编号或审批引用")
        require(not any(e["reference"] == reference and e["scope"]["action"] == scope["action"]
                        for e in entries.values()), "禁止换号、变更版本或元数据后重复使用同一动作授权")
        entries[key] = dict(state="recorded", created=now, expires=expires, reference=reference, scope=scope)
    else:
        require(key in entries, "授权不存在")
        entry = entries[key]
        if op == "revoke":
            require(entry["state"] == "recorded", "已撤回或已消费")
            entry.update(state="revoked", updated=now)
        else:
            require(match(entry, scope, now), "授权不匹配、已失效或已消费")
            if op == "consume":
                entry.update(state="consumed", updated=now)
    return entries[key]["state"]


def clean_tree(branch, sha):
    worktrees = run("git", "worktree", "list", "--porcelain", "-z").split(b"\0\0")
    paths = []
    for item in worktrees:
        data = dict(os.fsdecode(x).partition(" ")[::2] for x in item.split(b"\0") if x)
        if data.get("branch") == "refs/heads/" + branch:
            require(data["HEAD"] == sha and "prunable" not in data and "locked" not in data, "工作树不可用")
            paths.append(data["worktree"])
    require(len(paths) == 1, "需要唯一可用的任务工作树")
    root = paths[0]
    require(not run("git", "-C", root, "status", "--porcelain", "--untracked-files=all"), "工作树不干净")
    for name in ("MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-apply", "rebase-merge"):
        path = run("git", "-C", root, "rev-parse", "--git-path", name).decode().strip()
        require(not (Path(root) / path).exists(), "任务存在未完成操作")


def capture(a, data):
    branch = a.branch
    check_branch(branch)
    require(number(branch) == a.issue and SHA.fullmatch(a.head) and SHA.fullmatch(a.base), "工单或版本无效")
    require(value("rev-parse", "refs/heads/main") == value("rev-parse", "origin/main") == policy() == a.base,
            "主线、规范或依赖已变化")
    require(ancestor(a.base, a.head) and a.base != a.head, "请先核对上游变化与冲突")
    require(relay.head(branch) == a.head, "候选已变化")
    route = data["routes"].get(str(a.issue))
    require(route and route["branch"] == branch, "无法确认执行会话")
    task = load_record(branch, a.head)
    schema(task, branch, True)
    dependencies(task, a.base, a.head)
    clean_tree(branch, a.head)
    clean_tree("main", a.base)
    require(value("remote", "get-url", "--push", "origin") in
            {f"https://github.com/{REPO}.git", f"git@github.com:{REPO}.git"}, "推送目标不明确")
    refs = run("git", "ls-remote", "--heads", "origin", "main", branch).decode().splitlines()
    tips = {line.split()[1]: line.split()[0] for line in refs}
    target = tips.get("refs/heads/" + branch)
    require(tips.get("refs/heads/main") == a.base, "远端主线不一致")
    if a.action == "push":
        require(not target or (target != a.head and ancestor(target, a.head)), "远端已备份或不可快进")
    else:
        require(target == a.head, "远端分支不匹配")
    item = api(f"issues/{a.issue}")
    available(item)
    require(item["number"] == a.issue and "pull_request" not in item and
            item["issue_dependencies_summary"]["blocked_by"] == 0 and
            status(item) in ("in-progress", "in-review", "acceptance"), "工单不可用")
    require(api("git/ref/heads/main")["object"]["sha"] == a.base, "远端主线变化")
    prs = api("pulls?state=open&head=wht981:" + branch)
    require(len(prs) <= 1 and (not prs or a.action != "draft"), "PR 已存在或不唯一")
    if a.action == "merge":
        relay.gate(data, branch, a.head)
        info = remote(dict(head=a.head, main=a.base, clean=True, branch=branch))
        require(info["ci"] == "pass" and len(prs) == 1 and not info["draft"] and
                info["pr"] == prs[0]["number"], "合入前须另核全部放行条件")
    return dict(issue=a.issue, branch=branch, head=a.head, main=a.base, action=a.action,
                owner=task["owner"], route=route, depends=task["depends"], upstream=target,
                issue_version=item["updated_at"], prs=[p["updated_at"] for p in prs])


def command(args):
    p = argparse.ArgumentParser(prog="git work lifecycle permit")
    p.add_argument("op", choices=("record", "check", "consume", "revoke"))
    p.add_argument("id")
    p.add_argument("--issue", type=int)
    p.add_argument("--branch")
    p.add_argument("--action", choices=("push", "draft", "merge"))
    p.add_argument("--head")
    p.add_argument("--base")
    p.add_argument("--expires", type=int)
    p.add_argument("--user-reference")
    a = p.parse_args(args)
    require(re.fullmatch(r"[a-zA-Z0-9.-]{1,64}", a.id), "无效授权编号")
    if a.op != "revoke":
        require(all([a.issue, a.branch, a.action, a.head, a.base]), "请明确工单、分支、动作、主线与候选")
    # Coordinator only, serialized against handoffs. No mutable records in author worktrees.
    root = relay.location()
    with relay.ledger() as snapshot:
        require(value("branch", "--show-current") == "main" and relay.identity()
                and snapshot["routes"].get("0") == dict(thread=relay.identity(), branch=None), "仅主规划聊天可核对本人授权")
    # No ledger lock during GitHub calls. Compare the snapshot again under both locks.
    scope = None if a.op == "revoke" else capture(a, snapshot)
    with (root / "permit.lock").open("a") as lock, relay.ledger() as data:
        fcntl.flock(lock, fcntl.LOCK_EX)
        require(data == snapshot and value("branch", "--show-current") == "main", "协作记录或工作树已变化，先重新核对")
        if scope:
            require(value("rev-parse", "origin/main") == a.base, "主线已变化")
            clean_tree(a.branch, a.head)
            clean_tree("main", a.base)
        path = root / "permits.json"
        marker = root / "permits-initialized"
        require(not path.is_symlink() and not marker.is_symlink(), "授权目录异常")
        require(path.exists() or not marker.exists(), "授权记录缺失，先恢复")
        entries = decode(read_file(path)) if path.exists() else {}
        result = apply(entries, a.op, a.id, scope, int(time.time()), a.expires, a.user_reference)
        if a.op != "check":
            with tempfile.NamedTemporaryFile("w", dir=root, delete=False) as f:
                json.dump(entries, f, ensure_ascii=False)
                f.flush()
                os.fsync(f.fileno())
            os.replace(f.name, path)
            marker.touch()
        print(a.id, result, "仅核对授权范围，未执行远程操作，仍需按 REVIEW 核对全部条件。")
