"""Optional same-repository, read-only joins. PR checks and product evidence stay separate."""
from dashboard import sources
from dashboard.common import BRANCH, REPO, decode, run, sha
from dashboard.local import blobs, valid
from issues import STATES, relation
from .. import evidence
from ..inventory.readers import ERRORS
from .catalog import need

FAILURES = ERRORS + (SystemExit, IndexError)


def issue(n):
    row = sources.api(f"issues/{n}")
    need(row["number"] == n and "pull_request" not in row and row["state"] in ("open", "closed"),
         "工单不匹配")
    statuses = [l["name"][7:] for l in row["labels"] if l["name"].startswith("status:")]
    status = statuses[0] if len(statuses) == 1 and statuses[0] in STATES else "unknown"
    count = (row.get("issue_dependencies_summary") or {}).get("blocked_by")
    return dict(state=row["state"], status=status, blockedByCount=count)


def merged(name, commit, number):
    """Report the past PR only when its merge commit is exactly the main task change."""
    if not number:
        rows = sources.api(f"commits/{sha(commit)}/pulls?per_page=100")
        matches = [r["number"] for r in rows if r["merge_commit_sha"] == commit
                   and r["head"]["ref"] == name and r["base"]["ref"] == "main"]
        need(len(rows) < 100 and len(matches) == 1, "历史合入来源不明确")
        number = matches[0]
    need(type(number) is int and number > 0, "PR 编号无效")
    fields = ("number,headRefName,headRefOid,baseRefName,isCrossRepository,body,"
              "state,mergeCommit,statusCheckRollup")
    row = decode(run("gh", "pr", "view", str(number), "--repo", "github.com/" + REPO, "--json", fields))
    n = int(BRANCH.fullmatch(name)[1])
    need(row["number"] == number and row["headRefName"] == name and row["state"] == "MERGED"
         and row["isCrossRepository"] is False and row["mergeCommit"]["oid"] == commit
         and row["baseRefName"] == "main", "历史 PR 不匹配")
    head = sha(row["headRefOid"])
    kind = "Closes" if relation(row["body"], n) else "Refs"
    task = valid(dict(blobs({name: commit})).get(name, b""), name, archived=True)
    return dict(number=number, sha=head, merge=commit, link=kind, issue=n, scope="historical",
                ci=sources.ci(row["statusCheckRollup"]), review=sources.review(row["body"], head, task))


def pending(name, row, main, local):
    record = dict(number=row["number"], sha=row["sha"], issue=row["issue"], draft=row["draft"],
                  base=row["base"], link=row["link"], scope="open", ci="unknown", review="unknown")
    if local.get("head") != row["sha"] or row["base"] != main:
        return dict(record, ci="stale", review="stale")
    if row["link"] not in ("Refs", "Closes"):
        return record
    check = evidence.remote(dict(branch=name, head=row["sha"], main=main, clean=True))
    if (check.get("pr"), check.get("sha"), check.get("base")) == (row["number"], row["sha"], main):
        record.update(ci=check["ci"], review=row["review"], run=check.get("run"))
    return record


def fetch(ids, branches, changes, main):
    result = dict(issues={}, open={}, history={}, missing=[])
    for n in sorted(ids):
        try:
            result["issues"][str(n)] = issue(n)
        except FAILURES:
            result["missing"].append(f"issue/{n}")
    try:
        prs = sources.pulls()
        need(prs["main"] == main, "远端主线不同")
        for name, row in prs["rows"].items():
            if row["issue"] in ids:
                result["open"][name] = pending(name, row, main, branches.get(name, {}))
        if sha(sources.api("git/ref/heads/main")["object"]["sha"]) != main:
            raise ValueError("远端主线变化")
    except FAILURES:
        result["open"].clear()
        result["missing"].append("open-pr")
    for name, (commit, _, pr, _) in changes.items():
        try:
            result["history"][name] = merged(name, commit, pr)
        except FAILURES:
            result["missing"].append(f"pr/{pr or commit[:12]}")
    return result
