"""Validate independent review evidence from PR metadata, without running PR code."""
import json
import os
import re
import subprocess
from base64 import b64decode

from guard import require
from issues import verify_pr
from lifecycle import decode, load_record, no_overlap, record, schema


def verify(pr, task):
    head = pr["head"]["sha"]
    body = pr.get("body") or ""
    fields = {}
    for name in ("Head", "By", "Evidence", "Result"):
        matches = re.findall(rf"^Review-{name}:[ \t]*(.+?)\s*$", body, re.M)
        require(len(matches) == 1, f"PR 需提供一行 Review-{name}，参见 engineering/REVIEW.md")
        fields[name] = matches[0].strip()
    if task.get("boundary"):
        reviews = re.findall(r"^Review-Boundary:[ \t]*([^\r\n]+)", body, re.M)
        expected = {item.partition("=")[0] for item in task["boundary"]}
        found = set()
        for entry in reviews:
            domain, _, reason = entry.partition("=")
            require(domain not in found and len(reason.strip()) >= 8 and "<" not in reason
                    and entry.strip() not in task["boundary"], "每域需一条独立边界复验，不能照抄作者")
            found.add(domain)
        require(found == expected, "请按变更域补齐 Review-Boundary，参见 engineering/REVIEW.md")
    require(fields["Head"] == head, "独立审查必须指向当前 PR HEAD")
    require(fields["Result"] == "pass", "独立审查尚未通过")
    require(fields["By"].casefold() != task["owner"].casefold() and
            re.fullmatch(r"[\w.\-@/]+", fields["By"]), "需要不同于执行者的审查者")
    require(len(fields["Evidence"]) >= 12 and "<" not in fields["Evidence"],
            "请给出独立复核的检查、结果和未测项")


def github(path):
    repo = os.environ["GITHUB_REPOSITORY"]
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{repo}/{path}"]))


def earlier_scopes(other, branch, ref):
    path = record(branch)
    files = []
    page = 1
    while True:
        batch = github(f"pulls/{other['number']}/files?per_page=100&page={page}")
        files.extend(item["filename"] for item in batch)
        if len(batch) < 100:
            break
        page += 1
    if path in files:
        data = decode(b64decode(github(f"contents/{path}?ref={ref}")["content"]))
        schema(data, branch)
        return data
    # An older, incomplete draft still owns its actual changed files.
    return {"branch": branch, "scope": files}


def check_open_prs(pr, task):
    # Earlier PRs take precedence, so two overlapping PRs never block each other.
    page = 1
    while True:
        others = github(f"pulls?state=open&base=main&per_page=100&page={page}")
        for other in others:
            if other["number"] >= pr["number"]:
                continue
            branch = other["head"]["ref"]
            ref = other["head"]["sha"]
            if other["head"]["repo"] is None or other["head"]["repo"]["id"] != pr["base"]["repo"]["id"]:
                continue
            if not re.fullmatch(r"[a-z0-9-]+/[a-z0-9-]+", branch):
                continue
            no_overlap(task, [earlier_scopes(other, branch, ref)])
        if len(others) < 100:
            break
        page += 1


if __name__ == "__main__":
    with open(os.environ["GITHUB_EVENT_PATH"]) as stream:
        pr = json.load(stream)["pull_request"]
    task = load_record(pr["head"]["ref"], pr["head"]["sha"])
    verify_pr(pr, task)
    check_open_prs(pr, task)
    if pr["draft"]:
        print("Draft: independent review is required when marked ready.")
    else:
        verify(pr, task)
        print("Review record matches", pr["head"]["sha"])
