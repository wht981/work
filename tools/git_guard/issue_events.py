"""Run only from trusted main after CI or a GitHub Issue event. No PR checkout."""
import json
import os
import re

from issues import REPO, MANUAL, api, live, number, relation, require, status, transition


def issue_event(n):
    issue = live(n)
    if issue["state"] == "open":
        if status(issue) in (None, "done"):
            transition(issue, "blocked" if issue["issue_dependencies_summary"]["blocked_by"] else "backlog")
        return
    if issue.get("state_reason") != "completed":
        transition(issue, "deferred")
        return
    transition(issue, "done")
    page = 1
    while True:
        children = api(f"issues/{n}/dependencies/blocking?per_page=100&page={page}")
        for child in children:
            if child["repository_url"] != issue["repository_url"]:
                continue
            target = live(child["number"])
            if (target["state"] == "open" and status(target) == "blocked" and
                    target["issue_dependencies_summary"]["blocked_by"] == 0):
                transition(target, "ready")
        if len(children) < 100:
            break
        page += 1


def update_pr(pr, head, merged=False):
    if (pr["head"]["sha"] != head or pr["base"]["ref"] != "main"
            or (pr["head"]["repo"] or {}).get("full_name") != REPO):
        return
    if not merged and pr["state"] != "open":
        return
    n = number(pr["head"]["ref"])
    final = relation(pr.get("body"), n)
    issue = live(n)
    if issue["state"] == "closed":
        issue_event(n)
    elif status(issue) not in MANUAL:
        if merged:
            if not final:  # GitHub closes final deliveries. Never close an Issue from this script.
                transition(issue, "ready")
        elif status(issue) in {"in-progress", "in-review", "acceptance"}:
            stamped = re.findall(r"^Review-Head: ([a-f0-9]{40})\s*$", pr["body"], re.M)
            reviewed = not pr["draft"] and stamped == [head] and "Review-Result: pass" in pr["body"]
            transition(issue, "acceptance" if reviewed else "in-review")


def handle(event):
    require(event["repository"]["full_name"] == REPO, "仓库不匹配")
    if "issue" in event:
        issue_event(event["issue"]["number"])
    elif "workflow_run" in event:
        run = event["workflow_run"]
        if run["conclusion"] != "success" or run["event"] != "pull_request":
            return
        for item in run["pull_requests"]:
            update_pr(api(f"pulls/{item['number']}"), run["head_sha"])
    elif event.get("ref") == "refs/heads/main":
        for pr in api(f"commits/{event['after']}/pulls"):
            if pr["merged_at"] and pr["merge_commit_sha"] == event["after"]:
                update_pr(pr, pr["head"]["sha"], merged=True)


if __name__ == "__main__":
    with open(os.environ["GITHUB_EVENT_PATH"]) as stream:
        handle(json.load(stream))
