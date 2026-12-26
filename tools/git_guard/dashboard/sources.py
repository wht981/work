"""Fixed read-only GitHub queries and the installed relay list command."""
from pathlib import Path
import re

from issues import STATES, relation
from review import verify
from .common import BRANCH, REPO, branch_name, caption, decode, epoch, require, run, sha
from .local import blobs, git, valid


def relay():
    root = Path(git("rev-parse", "--git-common-dir").decode().strip()) / "work-relay"
    require(root.is_dir() and not root.is_symlink())
    for path in (root / "ledger.json", root / "lock"):
        require(path.is_file() and not path.is_symlink())
    data = decode(run("git", "work", "relay", "list"))
    result = {}
    for key, item in data.items():
        require(re.fullmatch(r"[0-9]+-[0-9]+-[a-z0-9-]{1,48}", key))
        event = item["events"][-1]
        require(item["level"] in ("block", "note"))
        require(event["action"] in ("report", "accept", "fixed", "defer", "reject", "decision",
                                    "pass", "fail", "agree"))
        result[key] = dict(source=branch_name(item["source"]), target=branch_name(item["target"]),
                           level=item["level"], rev=len(item["events"]), sha=sha(event["sha"]),
                           action=event["action"])
    return result


def api(route):
    return decode(run("gh", "api", "--hostname", "github.com", "--method", "GET",
                      f"repos/{REPO}/{route}"))


def pages(route):
    for page in range(1, 51):
        batch = api(f"{route}&per_page=100&page={page}")
        require(isinstance(batch, list))
        yield from batch
        if len(batch) < 100:
            return
    raise ValueError("truncated")


def issues():
    result = {}
    for item in pages("issues?state=all&sort=created&direction=asc"):
        if "pull_request" in item:
            continue
        number = item["number"]
        require(type(number) is int and number > 0 and str(number) not in result)
        labels = [label["name"][7:] for label in item["labels"] if label["name"].startswith("status:")]
        status = labels[0] if len(labels) == 1 and labels[0] in STATES else "unknown"
        count = (item.get("issue_dependencies_summary") or {}).get("blocked_by")
        blocked = None
        if count == 0:
            blocked = []
        elif count and item["state"] == "open":
            blocked = sorted(row["number"] for row in pages(f"issues/{number}/dependencies/blocked_by?state=open")
                             if row["state"] == "open" and row["repository_url"] == f"https://api.github.com/repos/{REPO}")
            require(all(type(n) is int for n in blocked))
            if len(blocked) != count:
                blocked = None
        epoch(item["updated_at"])
        require(item["state"] in ("open", "closed"))
        result[str(number)] = dict(title=caption(item["title"]), status=status, state=item["state"],
                                   updated=item["updated_at"], blockedBy=blocked)
    require(result)
    return result


def ci(checks):
    if not checks:
        return "unknown"
    outcomes = [c.get("conclusion") or c.get("state") or "PENDING" for c in checks]
    if any(s in ("FAILURE", "ERROR", "CANCELLED", "TIMED_OUT", "ACTION_REQUIRED", "STARTUP_FAILURE")
           for s in outcomes):
        return "failed"
    if not all(s == "SUCCESS" for s in outcomes):
        return "pending"
    policy = [c for c in checks if c.get("name") == "work-git-policy"]
    if not policy or any(c.get("workflowName") != "Work Git policy" or c.get("status") != "COMPLETED"
                         for c in policy):
        return "unknown"
    return "passed"


def review(body, oid, task):
    if not body:
        return "unknown"
    heads = re.findall(r"^Review-Head:[ \t]*(\S+)[ \t]*\r?$", body, re.M)
    if len(heads) != 1:
        return "unknown"
    if heads[0] != oid:
        return "stale"
    if re.search(r"^Review-Result:[ \t]*changes-requested\s*$", body, re.M):
        return "changes-requested"
    if not task:
        return "unknown"
    try:
        verify(dict(head=dict(sha=oid), body=body), task)
    except (SystemExit, TypeError, AttributeError):
        return "invalid"
    return "pass"


def pulls():
    fields = "number,headRefName,headRefOid,baseRefOid,isDraft,isCrossRepository,body,updatedAt,statusCheckRollup"
    items = decode(run("gh", "pr", "list", "--repo", "github.com/" + REPO, "--state", "open",
                       "--base", "main", "--limit", "501", "--json", fields))
    require(isinstance(items, list) and len(items) < 501)
    rows, bodies, omitted = {}, {}, []
    for item in items:
        name, number = item["headRefName"], item["number"]
        require(type(number) is int and number > 0)
        if item["isCrossRepository"] is not False or not BRANCH.fullmatch(name):
            omitted.append(number)
            continue
        require(name not in rows and type(item["isDraft"]) is bool)
        epoch(item["updatedAt"])
        issue = int(BRANCH.fullmatch(name)[1])
        body = item["body"] or ""
        try:
            link = "Closes" if relation(body, issue) else "Refs"
        except SystemExit:
            link = "unknown"
        bodies[name] = body
        rows[name] = dict(number=number, sha=sha(item["headRefOid"]), draft=item["isDraft"],
                          updated=item["updatedAt"], ci=ci(item["statusCheckRollup"]), issue=issue,
                          link=link, base=sha(item["baseRefOid"]))
    records = dict(blobs({k: v["sha"] for k, v in rows.items()}))
    for name, row in rows.items():
        task = valid(records.get(name, b""), name)
        row["review"] = review(bodies[name], row["sha"], task)
    return dict(rows=rows, omitted=omitted, main=sha(api("git/ref/heads/main")["object"]["sha"]))
