"""Read-only provenance for handoffs. Local measurements are advisory, never CI."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

from dashboard.common import decode, read_file
from dashboard.sources import api, relay
from guard import value, git, require, check_branch
from issues import REPO, number
from relay import archived
from lifecycle import record, schema, save
from .risk import assess, ROOT

CHECKS = {
    "policy": ("git", "work", "test"),
    "quality": ("git", "work", "quality"),
    "backend": ("git", "work", "backend"),
    "lint": ("npm", "run", "lint"),
    "records": ("sh", "app/cargo.sh", "test", "--locked", "--offline", "-p", "records", "--lib"),
}
ERRORS = (ValueError, OSError, KeyError, TypeError, AttributeError, subprocess.SubprocessError)


def policy():
    # In a development copy the tool is deliberately not a trusted installed snapshot.
    if ROOT.parent.name == "work-policy":
        return ROOT.name
    return "candidate"


def pin():
    branch = value("branch", "--show-current")
    check_branch(branch)
    head = value("rev-parse", "HEAD")
    base = value("rev-parse", "refs/heads/main")
    clean = not git("--no-optional-locks", "status", "--porcelain=v1", "-z", "--untracked-files=all")
    return dict(branch=branch, issue=number(branch), head=head, tree=value("rev-parse", head + "^{tree}"),
                main=base, policy=policy(), clean=clean)


def receipt_path(branch, check):
    folder = hashlib.sha256(branch.encode()).hexdigest()
    common = Path(value("rev-parse", "--git-common-dir")).resolve()
    location = common / "work-measurements" / folder
    require(not location.parent.is_symlink() and not location.is_symlink(), "检查记录目录异常")
    return location / (check + ".json")


def measure(name):
    before = pin()
    require(before["clean"], "先提交当前版本，再记录可复跑检查；未提交时可直接运行原命令")
    start = time.time()
    cmd = CHECKS[name]
    extra = {}
    result = subprocess.run(cmd, env=dict(os.environ, CI="1", WORK_QUIET="1", HEADLESS="1",
                                           BROWSER="none", PLAYWRIGHT_HTML_OPEN="never"),
                            stdout=subprocess.PIPE if name == "records" else None)
    code = result.returncode
    if name == "records":
        sys.stdout.buffer.write(result.stdout)
        try:
            from .features.catalog import catalog
            from .features.receipts import rust_outcomes
            refs = {ref for c in catalog().values() for ref in c["tests"]}
            extra["named"] = rust_outcomes(result.stdout, refs)
        except ERRORS:
            print("无法定位具名测试，保留原检查结果。", file=sys.stderr)
    same = before == pin()
    save(receipt_path(before["branch"], name), dict(pin=before, command=list(cmd),
         measured=int(start), seconds=round(time.time() - start, 2), result=code, stable=same, **extra))
    require(same, "检查中版本或工作树变化，结果已过期")
    return code


def observations(current, *, named=False):
    results = {}
    for name, cmd in CHECKS.items():
        try:
            data = decode(read_file(receipt_path(current["branch"], name)))
            if (data["command"] != list(cmd) or type(data["result"]) is not int
                    or type(data["measured"]) is not int or data["measured"] > time.time()):
                raise ValueError("invalid measurement")
            state = "failed" if data["result"] else "pass"
            if not (current["clean"] and data["stable"] is True and data["pin"] == current):
                state = "stale"
            results[name] = dict(state=state, head=data["pin"]["head"], measured=data["measured"],
                                 command=list(cmd))
            if named and name == "records" and state in ("pass", "failed") and isinstance(data.get("named"), dict):
                results[name]["named"] = data["named"]
        except ERRORS:
            results[name] = dict(state="unknown", command=list(cmd))
    return results


def feedback(current):
    try:
        rows = relay()
        related = {}
        for key, item in rows.items():
            if number(item["target"]) != current["issue"]:
                continue
            state = item["action"]
            if item["target"] != current["branch"]:
                if state in ("pass", "agree"):
                    state = "historical" if archived(item["target"]) else "stale"
            elif item["sha"] != current["head"] and state in ("accept", "fixed", "pass", "reject", "defer"):
                state = "stale"
            related[key] = dict(state=state, level=item["level"], rev=item["rev"], sha=item["sha"])
        gate = subprocess.run(["git", "work", "relay", "gate", current["branch"]],
                              text=True, capture_output=True, timeout=20)
        expected = f'Work-Relay: #{current["issue"]} {current["head"]} clear'
        status = ("clear" if gate.returncode == 0 and gate.stdout.strip() == expected else
                  "blocked" if "尚未通过独立复验" in gate.stderr else "unknown")
        return dict(state=status, items=related)
    except ERRORS:
        return dict(state="unknown", items={})


def remote(current):
    """A successful check from another commit, fork, base or workflow is not evidence."""
    unknown = dict(pr=None, ci="unknown")
    try:
        prs = api("pulls?state=all&base=main&head=wht981:" + current["branch"] + "&per_page=100")
        if len(prs) != 1:
            return unknown
        pr = prs[0]
        if any(pr[k]["repo"]["full_name"] != REPO for k in ("head", "base")):
            return unknown
        if pr["head"]["ref"] != current["branch"] or pr["base"]["ref"] != "main":
            return unknown
        info = dict(pr=pr["number"], sha=pr["head"]["sha"], base=pr["base"]["sha"],
                    url=pr["html_url"], state=pr["state"], draft=pr["draft"])
        if (info["sha"] != current["head"] or info["base"] != current["main"] or not current["clean"]
                or api("git/ref/heads/main")["object"]["sha"] != current["main"]):
            return dict(info, ci="stale")
        res = api("commits/" + current["head"] + "/check-runs?filter=all&per_page=100")
        if res["total_count"] != len(res["check_runs"]):
            return dict(info, ci="unknown")
        checks = [c for c in res["check_runs"] if c["name"] == "work-git-policy"
                  and c["app"]["id"] == 15368 and c["head_sha"] == current["head"]]
        runs = api("actions/workflows/git-policy.yml/runs?event=pull_request&head_sha=" +
                   current["head"] + "&per_page=100")
        if not checks or len(runs["workflow_runs"]) != runs["total_count"]:
            return dict(info, ci="unknown")
        matching = [r for r in runs["workflow_runs"] if any(
            p["number"] == info["pr"] and p["head"]["sha"] == info["sha"] and p["base"]["sha"] == info["base"]
            for p in r["pull_requests"])]
        if not matching or max(r["id"] for r in matching) != max(r["id"] for r in runs["workflow_runs"]):
            return dict(info, ci="unknown")
        latest = max(matching, key=lambda r: r["id"])
        jobs = [c for c in checks if c["check_suite"]["id"] == latest["check_suite_id"]]
        state = "unknown"
        if latest["status"] != "completed":
            state = "pending"
        elif latest["conclusion"] != "success":
            state = "failed"
        elif len(jobs) == 1 and jobs[0]["conclusion"] == "success" and jobs[0]["status"] == "completed":
            state = "pass"
        return dict(info, ci=state, run=latest["html_url"])
    except ERRORS:
        return unknown


def next_actor(data):
    if not data["clean"] or data["status"] != "ready":
        return "执行者 · 提交并交接"
    states = [r["state"] for r in data["relay"]["items"].values()]
    if any(s in ("stale", "fail", "report", "accept") for s in states):
        return "执行者 · 按当前提交回应"
    if "decision" in states:
        return "协调方与提出方 · 核实待决定项"
    if any(s in ("defer", "reject") for s in states):
        return "原提出方 · 核实延期或拒绝意见"
    if "fixed" in states:
        return "原提出方 · 复验"
    if data["relay"]["state"] != "clear":
        return "协调方 · 核实反馈"
    if any(r["state"] == "failed" for r in data["tests"].values()) or data["github"]["ci"] == "failed":
        return "执行者 · 核对失败"
    return "集成方 · 核实当前版独立审查、CI、本人授权"


def collect(online=False, previous=None):
    current = pin()
    task = decode(read_file(Path(record(current["branch"]))))
    schema(task, current["branch"])
    try:
        risk = assess(current["main"], current["head"], previous, task["base"])
    except ERRORS:
        risk = dict(level="L3", paths=[], reasons=["无法确认版本或差异"], mode="observe-only")
    if current["policy"] != current["main"]:
        risk.update(level="L3", reasons=risk["reasons"] + ["规范与业务主线版本不一致"])
    if not current["clean"]:
        risk.update(level="L3", reasons=risk["reasons"] + ["未提交内容不在证据范围"])
    data = dict(current, base=task["base"], status=task["status"], owner=task["owner"], risk=risk,
                tests=observations(current), relay=feedback(current),
                github=remote(current) if online else dict(pr=None, ci="unknown"),
                untested=task.get("risks", "unknown"), independent_review="unknown", human="unknown")
    require(current == pin(), "取证期间版本变化，请重试")
    data["next"] = next_actor(data)
    return data


def summary(data):
    checks = " ".join(k + "=" + v["state"] for k, v in data["tests"].items())
    return (f'#{data["issue"]} {data["branch"]} {data["status"]} {data["owner"]}\n'
            f'起点 {data["base"]}  主线 {data["main"]}\n候选 {data["head"]}  规范 {data["policy"]}\n'
            f'已提交差异 {len(data["risk"]["paths"])} 项，{data["risk"]["level"]} '
            f'{"、".join(data["risk"]["reasons"])}\n'
            f'本地观测 {checks}\nPR {data["github"].get("url", "unknown")}  CI {data["github"]["ci"]}  '
            f'relay {data["relay"]["state"]}\n独立审查与本人验收未推断。下一步 {data["next"]}')


def display(data):
    print(summary(data))
    print("改动", json.dumps(data["risk"]["paths"], ensure_ascii=False))
    if "sync" in data["risk"]:
        print("主线影响", json.dumps(data["risk"]["sync"], ensure_ascii=False))
    if "upstream" in data["risk"]:
        print("起点后变化", json.dumps(data["risk"]["upstream"], ensure_ascii=False))
    print("未测与例外（任务原记录）", json.dumps(data["untested"], ensure_ascii=False))
    for key, item in data["relay"]["items"].items():
        if item["state"] not in ("pass", "agree"):
            print(key, item["state"], item["sha"])
    print("使用 evidence --json 查看命令、版本和检查来源。")
