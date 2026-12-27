"""Join existing branch and evidence views only on demand. No status files or network."""
from collections import defaultdict
import os

from dashboard.common import BRANCH
from dashboard.local import git
from ..brief import normalize
from ..inventory.readers import ERRORS
from .catalog import VERSION, modules, need


def touches(a, b):
    return a == "." or a == b or a.startswith(b + "/") or b.startswith(a + "/")


def select(cards, scopes=(), issues=(), names=(), scenario=None):
    roots = modules()
    need(set(names) <= roots.keys(), "模块不存在，查看 git work backend modules")
    paths = set(map(normalize, scopes))
    hits = {}
    for key, c in cards.items():
        targets = {roots[name].rstrip("/") for name in c["modules"]}
        for action in c["actions"]:
            domain = action.split(".")[0]
            targets.update((f"contracts/src/api/{domain}.rs", f"design/api/domains/{domain}"))
        if (set(c["issues"]).intersection(issues) or set(c["modules"]).intersection(names)
                or scenario in c["cases"] or any(touches(a, b) for a in paths for b in targets)):
            hits[key] = c
    return hits


def current():
    branch = git("branch", "--show-current").decode().strip()
    from lifecycle import active
    own = next((r for r in active() if r["branch"] == branch), {})
    base = git("merge-base", "refs/heads/main", "HEAD").strip().decode()
    diff = git("diff", "--no-ext-diff", "--no-textconv", "--name-only", "--no-renames", "-z", base, "--")
    extra = git("ls-files", "--others", "--exclude-standard", "-z")
    paths = [os.fsdecode(p) for p in (diff + extra).split(b"\0") if p]
    match = BRANCH.fullmatch(branch)
    return paths + own.get("scope", []), [int(match[1])] if match else []


def collisions(cards, rows, focus=None):
    # Module scopes alone are too broad for a cross-branch rehearsal recommendation.
    cases = {s for card in (cards if focus is None else focus).values() for s in card["cases"]}
    seen = defaultdict(set)
    for row in rows:
        for c in cards.values():
            if row["issue"] not in c["issues"]:
                continue
            for case in cases.intersection(c["cases"]):
                seen[case].add(row["branch"])
    return {k: sorted(v) for k, v in sorted(seen.items()) if len(v) > 1}


def join(cards, inventory, records, evidence=None):
    wanted = {i for c in cards.values() for i in c["issues"]}
    main = inventory["main"]
    related = {}
    for name, row in inventory["rows"].items():
        if row["issue"] in wanted:
            related[name] = {k: row.get(k) for k in ("issue", "head", "integration", "mainCommit",
                                                       "remoteHead", "status", "tree")}
    links = {name: commit for name, commit in records.items()
             if BRANCH.fullmatch(name) and int(BRANCH.fullmatch(name)[1]) in wanted}
    out = dict(main=main, mainRecords=links, branches=related, observed=inventory["observed"],
               current=None, ci="unknown", independentReview="unknown", human="unknown", live="unknown")
    if evidence and evidence["issue"] in wanted:
        row = related.get(evidence["branch"], {})
        same = (row.get("head") == evidence["head"] and row.get("issue") == evidence["issue"]
                and evidence["clean"] and evidence["main"] == main == VERSION == evidence["policy"])
        tests = {k: v["state"] if same and v.get("head") == row.get("head") else
                 "unknown" if v["state"] == "unknown" else "stale" for k, v in evidence["tests"].items()}
        out["current"] = dict(branch=evidence["branch"], head=evidence["head"], tests=tests,
                              relay=evidence["relay"]["state"] if same else "unknown")
    return out


def observe(cards):
    from ..inventory.graph import collect
    from ..evidence import collect as local
    from dashboard.local import history
    snapshot = collect(False)
    records = {name: record[0] for name, record in history(snapshot["main"]).items()}
    branch = git("branch", "--show-current").decode().strip()
    match = BRANCH.fullmatch(branch)
    data = None
    if match and any(int(match[1]) in c["issues"] for c in cards.values()):
        try:
            data = local(online=False)
        except ERRORS + (SystemExit,):
            pass
    need(git("rev-parse", "refs/heads/main").decode().strip() == snapshot["main"], "主线已变，重新查询")
    return join(cards, snapshot, records, data)
