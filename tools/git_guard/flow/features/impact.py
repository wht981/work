"""Join existing branch and evidence views only on demand. No status files or network."""
from collections import defaultdict
import os

from dashboard.common import BRANCH
from dashboard.local import git
from ..brief import intersects, literal, normalize
from .catalog import VERSION, modules, need


def task_links(cards, tasks):
    """Derive links, never product approval. Keep the original issue list for spec hashing."""
    from .delivery import primary
    extras = defaultdict(set)
    for task in tasks:
        if "feature_plan" not in task:
            continue
        try:
            key = primary(task)
        except SystemExit as exc:
            raise ValueError(f"请核实功能任务 #{task['issue']}") from exc
        if key in cards:
            extras[key].add(task["issue"])
    result = dict(cards)
    for key, numbers in extras.items():
        card = cards[key]
        result[key] = dict(card, declared_issues=card["issues"], issues=sorted(numbers.union(card["issues"])))
    return result


def connected(cards):
    """Only explicit queries read active records and main's task blobs, never the default hint."""
    from dashboard.local import blobs, valid
    from lifecycle import active, ROOT
    main = git("rev-parse", "refs/heads/main").decode().strip()
    files = git("ls-tree", "-r", "--name-only", "-z", main, "--", ROOT + "feature/")
    names = [p.decode(errors="replace").removeprefix(ROOT).removesuffix(".json")
             for p in files.split(b"\0") if p.endswith(b".json")]
    tasks = list(active())
    tasks.extend(valid(raw, name, archived=True) for name, raw in
                 blobs({b: main for b in names if BRANCH.fullmatch(b)}))
    need(git("rev-parse", "refs/heads/main").decode().strip() == main, "主线已变化，请重新查询")
    return task_links(cards, tasks)


def select(cards, scopes=(), issues=(), names=(), scenario=None, *, changed=(), roots=None):
    roots = modules() if roots is None else roots
    need(set(names) <= roots.keys(), "模块不存在，查看 git work backend modules")
    paths = set(map(normalize, scopes)) | set(map(literal, changed))
    hits = {}
    for key, c in cards.items():
        targets = {roots[name].rstrip("/") for name in c["modules"]}
        for action in c["actions"]:
            domain = action.split(".")[0]
            targets.update((f"contracts/src/api/{domain}.rs", f"design/api/domains/{domain}"))
        if (set(c["issues"]).intersection(issues) or set(c["modules"]).intersection(names)
                or scenario in c["cases"] or any(intersects(a, b) for a in paths for b in targets)):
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
    return own.get("scope", []), [int(match[1])] if match else [], paths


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
