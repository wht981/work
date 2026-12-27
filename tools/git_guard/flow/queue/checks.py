"""Production side is observation only, with no target mutation API."""
import re
import subprocess

from dashboard.common import decode, run
from dashboard.sources import api
from flow import evidence
from guard import value, ancestor
import issues
import lifecycle
import review
import relay

ERRORS = (SystemExit, OSError, subprocess.SubprocessError, ValueError, TypeError,
          KeyError, AttributeError, IndexError)
THREADS = """
query($id:Int!){
  repository(owner:"wht981",name:"work"){
    pullRequest(number:$id){
      headRefOid baseRefOid reviewDecision
      reviewThreads(first:100){totalCount nodes{isResolved} pageInfo{hasNextPage}}
    }
  }
}
"""


def discussions(pr, head, base):
    result = decode(run("gh", "api", "--hostname", "github.com", "graphql",
                        "-f", "query=" + THREADS, "-F", "id=" + str(pr)))
    live = result["data"]["repository"]["pullRequest"]
    rows = live["reviewThreads"]
    return (not result.get("errors") and live["headRefOid"] == head and live["baseRefOid"] == base
            and live["reviewDecision"] in (None, "APPROVED")
            and rows["pageInfo"]["hasNextPage"] is False
            and len(rows["nodes"]) == rows["totalCount"]
            and all(row["isResolved"] is True for row in rows["nodes"]))


def authorization(key, pin):
    """Check only. Never create a ledger, register a grant or consume one."""
    if not key or not re.fullmatch(r"[A-Za-z0-9.-]{1,64}", key):
        return False
    root = relay.location()
    if not all((root / name).is_file() for name in
               ("ledger.json", "lock", "permits.json", "permit.lock")):
        return False
    result = run("git", "work", "lifecycle", "permit", "check", key, "--issue", str(pin["issue"]),
                 "--branch", pin["branch"], "--action", "merge", "--head", pin["head"],
                 "--base", pin["main"])
    return result.decode().startswith(key + " recorded ")


def ready_issue(item, n):
    issues.available(item)
    return (item["number"] == n and "pull_request" not in item
            and item["issue_dependencies_summary"]["blocked_by"] == 0
            and issues.status(item) in {"in-progress", "in-review", "acceptance"})


def gates(task, pin, item, pr, facts):
    """Check a single observation. Unknown and skipped evidence both block."""
    b, h, m, n = (pin[k] for k in ("branch", "head", "main", "issue"))
    lifecycle.schema(task, b, ready=True)
    if not ready_issue(item, n) or task["issue"] != n:
        raise ValueError("invalid issue")
    final = issues.relation(pr["body"], n)
    blocked = {}
    if final:
        subs = item["sub_issues_summary"]
        if type(subs["total"]) is not int or subs["total"] != subs["completed"]:
            blocked["unfinished-children"] = "执行者"
    if (pr["state"] != "open" or pr["head"]["ref"] != b or pr["head"]["sha"] != h
            or pr["base"]["ref"] != "main" or pr["base"]["sha"] != m
            or pr["number"] != facts.get("pr") or issues.CLOSING.search(pr["title"])
            or any(pr[side]["repo"]["full_name"] != issues.REPO for side in ("base", "head"))):
        blocked["pr-binding"] = "执行者"
    if pr["draft"] is not False:
        blocked["draft"] = "送审方"
    if pr.get("mergeable") is not True or pr.get("mergeable_state") != "clean":
        blocked["mergeability"] = "集成方"
    try:
        review.verify(pr, task)
    except SystemExit:
        blocked["review"] = "独立审查者"
    receipts = [s for s in pr["body"].splitlines() if s.startswith("Work-Relay:")]
    if receipts != [f"Work-Relay: #{n} {h} clear"] or facts.get("relay") != "clear":
        blocked["relay"] = "原提出方"
    if facts.get("ci") != "pass":
        blocked["required-ci"] = "执行者"
    for key, owner in (("current", "执行者"), ("discussions", "讨论提出方"), ("authorized", "本人和集成方")):
        if facts.get(key) is not True:
            blocked[key] = owner
    return dict(blockers=blocked, delivery="final" if final else "partial",
                pr=pr["number"], run=facts.get("run"))


def examine(task, branch, head, base, online, key):
    if not task:
        return dict(blockers={"task": "执行者"})
    pin = dict(issue=task["issue"], branch=branch, head=head, main=base, clean=True)
    try:
        lifecycle.dependencies(task, base, head)
        if not ancestor(base, head) or head == base:
            return dict(blockers={"base": "执行者"})
        if not online:
            return dict(blockers={"offline": "集成方"})
        item = api(f'issues/{task["issue"]}')
        if not ready_issue(item, task["issue"]):
            return dict(blockers={"issue": "执行者"})
        remote = evidence.remote(pin)
        if not remote.get("pr"):
            return dict(blockers={"pr-missing-or-unknown": "送审方核对已有 PR"})
        number = remote["pr"]
        pr = api(f"pulls/{number}")
        current = (value("rev-parse", "origin/main") == base == evidence.policy()
                   and api("git/ref/heads/main")["object"]["sha"] == base)
        feedback = evidence.feedback(pin)
        facts = dict(remote, current=current, relay=feedback["state"],
                     discussions=discussions(number, head, base))
        try:
            facts["authorized"] = authorization(key, pin)
        except ERRORS:
            facts["authorized"] = False
        if api(f"pulls/{number}") != pr or api(f'issues/{task["issue"]}') != item:
            return dict(blockers={"changed": "集成方"})
        return gates(task, pin, item, pr, facts)
    except ERRORS:
        return dict(blockers={"missing-or-stale-evidence": "集成方"})
