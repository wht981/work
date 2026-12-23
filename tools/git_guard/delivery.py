"""Compare pinned prototype sources offline and back up a single authorized task."""
import argparse
import json
import re
import subprocess

from guard import ancestor, check_branch, check_range, exists, require, value
from lifecycle import load_record, schema

SOURCE = "p0/9-d-experience"
PATH = "engineering/p0/D/workspace"
PIN = "ui/prototype.json"


def compare(ref):
    if not exists(f"{ref}:{PIN}"):
        return "未登记原型版本"
    data = json.loads(value("show", f"{ref}:{PIN}"))
    keys = ("base", "preview", "reviewed", "workspace")
    require(isinstance(data, dict) and all(isinstance(data.get(k), str) and
            re.fullmatch("[0-9a-f]{40}", data[k]) for k in keys), "原型版本记录无效")
    base, preview, reviewed, tree = (data[k] for k in keys)
    if not all(exists(f"{sha}:{PATH}") for sha in (base, preview, reviewed)):
        return "缺少已登记原型对象，请获取 #9 来源分支"
    require(ancestor(base, preview) and ancestor(preview, reviewed)
            and value("rev-parse", f"{reviewed}:{PATH}") == tree, "原型记录的顺序或目录树不一致")
    tips = {value("rev-parse", r) for r in ("refs/heads/" + SOURCE, "refs/remotes/origin/" + SOURCE)
            if exists(r)}
    if not tips:
        return "本机没有 #9 分支，无法比较最新提交"
    for sha in sorted(tips):
        if not ancestor(sha, reviewed) and not ancestor(reviewed, sha):
            return "#9 来源分叉，请人工核对"
        if not exists(f"{sha}:{PATH}"):
            return "#9 来源缺少工作区"
        if ancestor(reviewed, sha) and value("rev-parse", f"{sha}:{PATH}") != tree:
            return f"#9 原型有更新，已比对 {reviewed[:8]}，待核对 {sha[:8]}"
    if all(t != reviewed and ancestor(t, reviewed) for t in tips):
        return "本机 #9 分支早于已登记版本，请更新来源"
    return ""


def prompt():
    # Only committed main metadata and local Git refs. Never read task code or contact origin.
    ref = "refs/remotes/origin/main"
    if not exists(f"{ref}:{PIN}"):
        return ""
    try:
        note = compare(ref)
    except (SystemExit, ValueError, subprocess.CalledProcessError):
        note = "原型版本记录需检查"
    return "\n" + note + "。用 git work delivery 查看。只读提醒。" if note else ""


def validate(branch, head):
    check_branch(branch)
    require(value("branch", "--show-current") == branch and value("rev-parse", "HEAD") == head,
            "授权版本或当前分支已变化")
    require(not value("status", "--porcelain", "--untracked-files=all"), "工作树仍有未提交内容")
    origin = value("remote", "get-url", "--all", "origin")
    require(origin and "\n" not in origin and value("remote", "get-url", "--push", "--all", "origin") == origin,
            "须使用唯一且相同的 origin 读写地址")
    require(not ancestor(head, "refs/remotes/origin/main"), "无待备份任务提交")
    schema(load_record(branch, head), branch, ready=True)


def backup(branch, head):
    validate(branch, head)
    subprocess.run(["git", "work", "doctor"], check=True)
    check_range(branch, "refs/remotes/origin/main", head)
    subprocess.run(["git", "work", "test"], check=True)
    validate(branch, head)
    ref = "refs/heads/" + branch
    subprocess.run(["git", "push", "--no-follow-tags", "--recurse-submodules=no",
                    "origin", head + ":" + ref], check=True)
    require(value("ls-remote", "--refs", "origin", ref) == head + "\t" + ref,
            "远端回读失败，请核对后再试")
    print("已核实同名分支", branch, head)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--push", nargs=2, metavar=("BRANCH", "FULL_SHA"),
                        help="仅在本人已授权该分支和提交后，检查并备份，不开 PR")
    args = parser.parse_args()
    if args.push:
        backup(*args.push)
    else:
        note = compare("HEAD")
        require(not note, note)
        print("当前提交已对照本机可见的 #9 工作区。这不代表全部功能已接入。")
