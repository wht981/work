"""Derive advisory signals only. No gate, notification or selection side effects."""
from .common import BRANCH, epoch
from .report import assess


def issue_actions(issues):
    actions = {}
    roles = {"needs-decision": "本人决定", "acceptance": "本人验收", "blocked": "协调方核查阻塞",
             "changes-requested": "原负责人返工"}
    for key, item in issues.items():
        if item["state"] != "open":
            continue
        role = roles.get(item["status"])
        if item["blockedBy"]:
            role = (role + " · " if role else "") + "前置负责人 " + "、".join("#" + str(n) for n in item["blockedBy"])
        if role:
            actions["issue/" + key] = f"#{key} {item['title']} → {role}"
    return actions


def relay_actions(cases, work, archived):
    actions, blocked = {}, set()
    for key, event in cases.items():
        name = event["target"]
        target = BRANCH.fullmatch(name)[1]
        source = BRANCH.fullmatch(event["source"])[1]
        action = event["action"]
        if action in ("pass", "agree") and name in archived:
            continue
        current = work.get(name, {}).get("sha") or archived.get(name, {}).get("head")
        if not current:
            action = "未知版本"
        elif event["sha"] != current and action in ("accept", "fixed", "pass", "reject", "defer"):
            action = "旧版本"
        if action in ("pass", "agree"):
            continue
        role = f"#{target} 负责人"
        if action in ("fixed", "defer", "reject"):
            role = f"#{source} 原提出方复验"
        if action in ("decision", "未知版本"):
            role = "主规划核实归属与决定"
        if event["level"] == "block":
            blocked.add(target)
        actions["relay/" + key] = f"{key} r{event['rev']} {event['level']} {action} @{event['sha'][:9]} → {role}"
    return actions, blocked


def warnings(row, pr, now, opts):
    alerts = []
    if row["tree"] in ("dirty", "unknown"):
        alerts.append("工作树有改动，未计入提交" if row["tree"] == "dirty" else "工作树不可读")
    if not row["recordValid"]:
        alerts.append("任务记录缺失或无效")
    if row["overlaps"]:
        alerts.append("同号或范围重叠，协调方核查 " + "、".join(row["overlaps"]))
    if row["integration"] == "uncertain":
        alerts.append("主线有同名记录，差异不符，核对后续提交")
    if row["behind"] >= opts.behind:
        alerts.append(f"落后 main {row['behind']} 提交，负责人核对基线")
    if pr and pr["sha"] != row["sha"]:
        alerts.append("本地与 PR 不同，负责人核对版本")
    if row["tracking"] and row["tracking"] != row["sha"]:
        alerts.append("本地跟踪引用不同，核查来源")
    if row["tree"] != "unknown" and row["recordValid"]:
        if row["committed"] == "ready" and now - epoch(row["updated"]) >= opts.queue_days * 86400:
            alerts.append(f"交付积压 ≥{opts.queue_days}天，协调方核对审查/验收")
        elif row["task"] == "active" and now - epoch(row["updated"]) >= opts.idle_days * 86400:
            alerts.append(f"无新提交 ≥{opts.idle_days}天，负责人确认进展")
    return alerts


def compose(data, live, now, opts):
    local = data.get("git", {})
    main = local.get("main", {})
    archived, work = local.get("archived", {}), local.get("work", {})
    remote, issues = data.get("prs", {}), data.get("issues", {})
    prs = remote.get("rows", {})
    actions = issue_actions(issues)
    pending, blocked = relay_actions(data.get("relay", {}), work, archived)
    actions.update(pending)
    current = main.get("sha") if "git" in live else None
    if "prs" in live and remote.get("main") != current:
        actions["base"] = "本地 main 和 GitHub 基线未对齐 → 集成方核实"
        current = None
    trusted = "report" in live and data["report"]["digest"] == opts.trust_report
    report = assess(data.get("report"), current, work, prs if "prs" in live else {}, now,
                    opts.hours, trusted)
    branches = {}
    for name in sorted(work.keys() | prs.keys()):
        row, pr = work.get(name), prs.get(name)
        key = str((row or pr)["issue"])
        issue = issues.get(key, {})
        alerts = warnings(row, pr, now, opts) if row else ["仅见开放 PR，核对本地来源"]
        if key in blocked:
            alerts.append("relay 阻塞")
        if name == "integration/50-delivery-alignment" or pr and pr["number"] == 53:
            alerts.append("#53 单列")
        if pr and pr["base"] != main.get("sha"):
            alerts.append("PR 基线不同，集成方核查")
        if pr and (pr["ci"] == "failed" or pr["review"] in ("stale", "invalid", "changes-requested")):
            actions["pr/" + str(pr["number"])] = f"PR #{pr['number']} → #{key} 负责人核查 CI 或审查记录"
        if "issues" in live and (issue.get("state") != "open" or issue.get("blockedBy") != []
                                 or issue.get("status") in ("blocked", "changes-requested", "deferred", "unknown")):
            alerts.append("工单状态或依赖需核对")
        eligible = bool(current and "relay" in live and row and row["committed"] == "ready"
                        and (not opts.online or {"issues", "prs"}.issubset(live))
                        and row["ahead"] and not alerts)
        if eligible and pr:
            eligible = "prs" in live and pr["ci"] == "passed" and pr["link"] != "unknown"
        branches[name] = dict(local=row, pr=pr, prCached=bool(pr and "prs" not in live),
                              issue=int(key), issueStatus=issue.get("status", "unknown"),
                              signals=alerts, candidate=bool(eligible), acceptance="待本人验收"
                              if "issues" in live and issue.get("status") == "acceptance" else "未知")
    return dict(main=main, githubMain=remote.get("main"), archived=archived, branches=branches,
                issues=issues, relay=data.get("relay", {}), actions=actions, rehearsal=report,
                coverage=dict(detached=local.get("detached"), ignored=local.get("ignored"),
                              omittedPRs=remote.get("omitted")))


def changes(previous, board):
    """Only changed records and explicit removals. Volatile observation times live outside board."""
    output = {}
    for key, value in board.items():
        if key in ("branches", "archived", "issues", "actions", "relay"):
            before = previous.get(key, {})
            updates = {name: value.get(name) for name in sorted(before.keys() | value.keys())
                       if before.get(name) != value.get(name)}
            if updates:
                output[key] = updates
        elif previous.get(key) != value:
            output[key] = value
    return output
