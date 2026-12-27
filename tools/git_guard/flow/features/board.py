"""One observation for all rows. Only positive evidence from the exact subject may be displayed."""
from dashboard import sources
from dashboard.common import BRANCH
from dashboard.local import git, history, references
from .. import evidence
from ..inventory.graph import collect
from . import github, receipts
from .catalog import VERSION, need
from .impact import join


def number(name):
    return int(BRANCH.fullmatch(name)[1])


def inspect_checks(name, row, main):
    head, tree = row["head"], row.get("tree") or {}
    if not head or not BRANCH.fullmatch(name):
        return {}
    pin = dict(issue=number(name), branch=name, head=head, main=main, policy=VERSION,
               tree=git("rev-parse", head + "^{tree}").decode().strip(),
               clean=tree.get("state") == "clean" and not tree.get("operation") and tree.get("head") == head)
    try:
        checks = evidence.observations(pin, named=True)
    except github.FAILURES:
        return {}
    facts = {}
    for key, result in checks.items():
        if result["state"] == "unknown":
            continue
        if not pin["clean"] or result["head"] != head or VERSION not in (main, "candidate"):
            facts[key] = dict(state="stale")
        else:
            facts[key] = {k: result[k] for k in ("state", "head", "measured", "named") if k in result}
    return facts


def feedback(items, rows, changes, wanted):
    related = {}
    for key, event in items.items():
        name = event["target"]
        if not wanted.intersection((number(name), number(event["source"]))):
            continue
        local = rows.get(name, {})
        action = event["action"]
        state = action
        if name in changes and (not local.get("head") or local["integration"] in ("ancestor", "squash")):
            state = "historical" if action in ("pass", "agree") else "check-history"
        elif not local.get("head"):
            state = "unknown"
        elif action in ("accept", "fixed", "pass", "reject", "defer") and local["head"] != event["sha"]:
            state = "stale"
        related[key] = dict(event, state=state)
    return related


def common_state(states):
    known = set(states)
    return "unknown" if not known else next(iter(known)) if len(known) == 1 else "mixed"


def coverage(card, run):
    names = run.get("named", {})
    measured = {ref: names.get(ref, "unknown") for ref in card["tests"]}
    state = run.get("state", "unknown")
    if not measured:
        state = "unmapped"
    elif state == "pass":
        state = "pass" if all(v == "ok" for v in measured.values()) else "incomplete"
    elif state == "failed" and not any(v == "FAILED" for v in measured.values()):
        state = "suite-failed"
    return dict(state=state, named=measured)


def project(key, card, data, records):
    ids = set(card["issues"])
    remote = data["github"]
    historical = [k for k in data["mainRecords"] if number(k) in ids]
    local = {k: v for k, v in data["branches"].items() if v["issue"] in ids}
    pending = [k for k, v in local.items() if v["integration"] not in ("ancestor", "squash")]
    prs = {k: v for k, v in remote["open"].items() if v["issue"] in ids}
    past = {k: v for k, v in remote["history"].items() if v["issue"] in ids}
    tasks = sorted(set(pending) | prs.keys())
    events = {k: v for k, v in data["feedback"].items()
              if ids.intersection((number(v["source"]), number(v["target"])))}
    blocked = [k for k, v in events.items() if number(v["target"]) in ids
               and v["level"] == "block" and v["state"] not in ("pass", "historical")]
    target = data["target"]
    candidates = {k: coverage(card, local[k]["checks"]["records"]) for k in pending
                  if "records" in local[k].get("checks", {})}
    issues = {str(n): remote["issues"].get(str(n), {"status": "unknown"}) for n in sorted(ids)}
    return dict(title=card["title"], decision=card["decision"], purpose=card["purpose"],
                gap=card["gap"], cases=card["cases"], issues=issues, main=historical, pending=tasks,
                feedback=list(events), attention=blocked, openPRs=list(prs), historicalPRs=list(past),
                ci=common_state(prs.get(k, {}).get("ci", "unknown") for k in tasks),
                review=common_state(prs.get(k, {}).get("review", "unknown") for k in tasks),
                tests=coverage(card, target.get("records", {})), candidateTests=candidates,
                product=receipts.product(records, key, card, target["head"]))


def observe(cards, *, online=False, at="main", records=None):
    snapshot = collect(False)
    main = snapshot["main"]
    rows = snapshot["rows"]
    wanted = {n for c in cards.values() for n in c["issues"]}
    need(at == "main" or (BRANCH.fullmatch(at) and at in rows and rows[at]["head"]), "请选择本地任务分支或 main")
    changes = history(main)
    links = {name: row for name, row in changes.items() if BRANCH.fullmatch(name) and number(name) in wanted}
    branch = git("branch", "--show-current").decode().strip()
    current = None
    if BRANCH.fullmatch(branch) and number(branch) in wanted:
        try:
            current = evidence.collect(online=False)
        except github.FAILURES:
            pass
    data = join(cards, snapshot, {k: v[0] for k, v in links.items()}, current)
    for name, row in data["branches"].items():
        row["checks"] = inspect_checks(name, row, main)
    target = dict(branch=at, head=main)
    if at != "main":
        check = data["branches"].get(at, {}).get("checks")
        if check is None:
            check = inspect_checks(at, rows[at], main)
        target.update(head=rows[at]["head"], records=check.get("records", {}))
    else:
        # Never transfer test outcomes from a pre-squash SHA to main.
        for row in data["branches"].values():
            if row["head"] == main and "records" in row["checks"]:
                target["records"] = row["checks"]["records"]
                break
    data["target"] = target
    data["mainPRs"] = {name: row[2] for name, row in links.items()}
    try:
        data["feedback"] = feedback(sources.relay(), rows, changes, wanted)
        data["relaySource"] = "local"
    except github.FAILURES:
        data.update(feedback={}, relaySource="unknown")
    data["github"] = github.fetch(wanted, data["branches"], links, main) if online else dict(
        issues={}, open={}, history={}, missing=["offline"])
    data["features"] = {k: project(k, c, data, records or {}) for k, c in cards.items()}
    if len(cards) == 1:
        feature = next(iter(data["features"].values()))
        data.update(ci=feature["ci"], independentReview=feature["review"],
                    human=feature["product"]["human"]["state"], live=feature["product"]["live"]["state"])
    heads, _ = references()
    need(heads["main"][0] == main and all(heads.get(k, (None,))[0] == v["head"] for k, v in rows.items()
                                         if v.get("issue") in wanted or k == at), "版本已变，重新查询")
    return data
