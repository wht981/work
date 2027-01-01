"""Issue identity, live GitHub checks and status labels for Work."""
import argparse
import json
import os
import re
import subprocess
import sys
import time
from urllib.parse import quote

REPO = "wht981/work"
STATES = {"backlog", "ready", "in-progress", "in-review", "acceptance", "done",
          "blocked", "needs-decision", "changes-requested", "deferred"}
MANUAL = {"blocked", "needs-decision", "changes-requested", "deferred"}
CLOSING = re.compile(r"(?i)\b(?:close[sd]?|fix(?:es|ed)?|resolve[sd]?)\s*:?\s*(?:[\w.-]+/[\w.-]+)?(?:#\d+|https?://github\.com/[^\s]+/issues/\d+)")
REF = re.compile(r"(?im)^refs[ \t]+#([0-9]+)[ \t]*\r?$")


def require(ok, message):
    if not ok:
        raise SystemExit("Work Issues: " + message)


def number(branch):
    match = re.fullmatch(r"[a-z0-9-]+/([1-9][0-9]*)-[a-z0-9]+(?:-[a-z0-9]+)*", branch)
    require(match, f"任务分支应为 类型/工单号-主题，收到 {branch!r}")
    return int(match[1])


def association(task, branch):
    n = number(branch)
    require(type(task.get("issue")) is int and task["issue"] == n, "分支与任务 Issue 编号不一致")
    return n


def commit_message(message, n, append=False):
    require(not CLOSING.search(message), "Commit 只能引用，关闭工单请在最终 PR 中写 Closes")
    references = REF.findall(message)
    if append and not references:
        return message.rstrip() + f"\n\nRefs #{n}\n"
    require(references == [str(n)], f"每个提交必须单独写一行 Refs #{n}，不能重复或错号")
    return message


def relation(body, n):
    body = body or ""
    lines = [s.strip() for s in body.splitlines() if re.fullmatch(r"(?i)(?:refs|closes) #\d+", s.strip())]
    require(lines in ([f"Refs #{n}"], [f"Closes #{n}"]), f"PR 正文需有唯一一行 Refs #{n} 或 Closes #{n}")
    require(body.strip("\r\n").splitlines()[0] == lines[0],
            "请将 Issue 关联放在 PR 正文首行，不可隐藏在注释或代码块中")
    final = lines[0].startswith("Closes")
    require(len(CLOSING.findall(body)) == int(final), "发现额外或错误的关闭指令")
    return final


def api(route, payload=None, method="GET"):
    # Only issue-label mutations and reads. Never run issue content as commands.
    cmd = ["gh", "api", "--hostname", "github.com", "-X", method, f"repos/{REPO}/{route}"]
    if payload is not None:
        cmd += ["--input", "-"]
    for attempt in range(4):
        proc = subprocess.run(cmd, input=json.dumps(payload) if payload is not None else None,
                              capture_output=True, text=True)
        if proc.returncode == 0:
            return json.loads(proc.stdout or "null")
        if method == "DELETE" and "HTTP 404" in proc.stderr:
            return None  # Verify the resulting state below, including ambiguous retries.
        if not any(s in proc.stderr for s in ("EOF", "timeout", "TLS", "connection reset")):
            break
        time.sleep(attempt + 1)
    raise SystemExit(f"无法核对 GitHub {route}，请确认登录、网络与权限。{proc.stderr[:250]}")


def labels(issue):
    return {item["name"] for item in issue["labels"]}


def status(issue):
    names = [s[7:] for s in labels(issue) if s.startswith("status:")]
    require(len(names) <= 1, f"#{issue['number']} 有多个状态，请先核对")
    return names[0] if names else None


def live(n):
    issue = api(f"issues/{n}")
    require(issue.get("number") == n and "pull_request" not in issue, f"#{n} 不是本库 Issue")
    return issue


def available(issue):
    require(issue["state"] == "open" and "type:epic" not in labels(issue), "需要开放的可执行 Issue")
    require("issue_dependencies_summary" in issue, "无法核实工单依赖")
    require(not issue["issue_dependencies_summary"]["blocked_by"], "仍有未关闭的依赖")
    require(status(issue) not in ("blocked", "deferred", "done"), "工单处于阻塞、暂缓或完成状态")


def transition(issue, new):
    require(new in STATES, "未知状态")
    require((new == "done") == (issue["state"] == "closed" and issue.get("state_reason") == "completed"),
            "只有已完成的工单才可标记 done")
    wanted = "status:" + new
    previous = {s for s in labels(issue) if s.startswith("status:")}
    if previous == {wanted}:
        return
    route = f"issues/{issue['number']}/labels"
    if wanted not in previous:
        api(route, {"labels": [wanted]}, "POST")
    for old in previous - {wanted}:
        api(route + "/" + quote(old, safe=""), method="DELETE")
    require(status(live(issue["number"])) == new, "状态标签写入未确认，请核对并发更新")


def feature_link(issue, key):
    """Only an explicit, unique first line can associate a task with a product feature."""
    from conversation import live_role
    live_role(issue, key)
    lines = (issue.get("body") or "").splitlines()
    markers = [line for line in lines if re.match(r"(?i)^\s*Work-Feature\s*:", line)]
    if not key and not markers:
        return
    require(key and markers == [f"Work-Feature: {key}"] and lines[0] == markers[0],
            "产品工单首行须唯一写 Work-Feature: 功能编号，并与预检关联一致")


def claim(n, task=None):
    issue = live(n)
    available(issue)
    require(status(issue) == "ready", f"#{n} 不可重复领取，请核实原会话和当前状态")
    feature_link(issue, (task or {}).get("feature_plan", "").partition(":")[0])
    from conversation import strict_lines
    LINES = strict_lines()
    if n in LINES:
        from lifecycle import schema
        require(task and task.get("branch") == LINES[n].branch, "须从已核实的批次任务领取")
        schema(task, LINES[n].branch)
        from bot_project import LINES as bot_lines, baseline as require_previous, require_bound
        import client_wave
        if n in client_wave.LINES:
            client_wave.baseline(task["base"])
            client_wave.require_bound(n, task)
        if n in bot_lines:
            require_previous(task["base"])
            require_bound(n, task)
        if LINES[n].branch.startswith("test/"):
            require(not any(k.startswith("feature_") for k in task), "独立测试不得取得功能回执")
    if n in LINES or (task and "feature_plan" in task):
        from flow.features.dispatch import baseline, require_free
        from flow.features.delivery import primary
        if "feature_plan" in task:
            require(association(task, task["branch"]) == n and primary(task), "预检工单不匹配")
        try:
            require_free({n})
            require(baseline() == task["base"], "主线已变化，先重新预检")
        except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
            raise SystemExit(f"无法确认派工，工单未领取。{error}") from error
    transition(issue, "in-progress")


def resume_claim(n):
    """Offline preparation still needs the original task, fresh ownership and live binding."""
    from guard import value
    from lifecycle import active, decode, no_overlap, record, schema
    from pathlib import Path
    branch = value("branch", "--show-current")
    task = None
    from conversation import strict_lines
    LINES = strict_lines()
    if n in LINES:
        require(branch == LINES[n].branch, "请在对应批次分支领取")
    from flow import launch
    if str(n) in launch.load() or n in LINES or (branch.startswith("feature/") and number(branch) == n):
        require(number(branch) == n, "请在对应工单分支领取")
        from flow.features.delivery import check
        file = Path(record(branch))
        require(file.is_file(), "请先用 lifecycle start 准备功能任务")
        task = decode(file.read_bytes())
        schema(task, branch)
        check(task, "refs/heads/main", starting=n in LINES)
        no_overlap(task, active())
    with launch.locked():
        launch.check(n, task)
        claim(n, task)
        if task:
            launch.consumed(task)


def verify_pr(pr, task):
    n = association(task, pr["head"]["ref"])
    require(pr["base"]["ref"] == "main", "工单交付只面向 main")
    final = relation(pr.get("body"), n)
    require(not CLOSING.search(pr["title"]), "PR 标题不能附带关闭指令")
    issue = live(n)
    available(issue)
    feature_link(issue, task.get("feature_plan", "").partition(":")[0])
    require(status(issue) in {"in-progress", "in-review", "acceptance", "changes-requested"},
            "请先领取工单并处理待决定事项")
    if not pr.get("draft", True):
        require(status(issue) != "changes-requested", "返工未复验，不可放行")
        receipts = re.findall(r"^Work-Relay:[^\n]*", pr.get("body", ""), re.M)
        expected = f"Work-Relay: #{n} {pr['head']['sha']} clear"
        require([x.rstrip() for x in receipts] == [expected],
                "非草稿 PR 须附 git work relay gate 生成的当前工单及提交复验回执")
    if final:
        summary = issue.get("sub_issues_summary", {})
        require(summary.get("total", 0) == summary.get("completed", 0), "不能提前关闭含未完成子项的工单")
    return final


if __name__ == "__main__":
    if sys.argv[1:2] == ["title"]:
        from thread_titles import main
        sys.exit(main(sys.argv[2:], live))
    parser = argparse.ArgumentParser()
    parser.add_argument("issue", type=int)
    parser.add_argument("state", nargs="?", choices=sorted(STATES | {"claim"}))
    args = parser.parse_args()
    current = live(args.issue)
    if args.state == "claim":
        resume_claim(args.issue)
        current = live(args.issue)
    elif args.state:
        if args.state in {"ready", "in-progress", "in-review", "acceptance"}:
            require(not current["issue_dependencies_summary"]["blocked_by"], "前置任务尚未完成")
        if args.state == "in-progress":
            from flow import launch
            with launch.locked():
                launch.unreserved({args.issue})
                transition(current, args.state)
        else:
            transition(current, args.state)
        current = live(args.issue)
    print(current["html_url"], current["title"], status(current), current["issue_dependencies_summary"])
