"""Deterministic in-memory twin. No IO, live token, or injectable command."""
from copy import deepcopy

from flow.permit import apply, match
from issues import REPO
from .checks import gates, ERRORS

BASE, HEAD, RESULT = "a" * 40, "b" * 40, "c" * 40
BRANCH = "chore/901-synthetic"
PIN = dict(branch=BRANCH, head=HEAD, main=BASE, issue=901)
TASK = dict(branch=BRANCH, issue=901, base=BASE, depends=[], scope=["docs/"],
            status="ready", owner="fixture", goal="sample", acceptance="test",
            evidence="offline", risks="simulation", next="read")
ITEM = dict(number=901, state="open", issue_dependencies_summary=dict(blocked_by=0),
            labels=[dict(name="status:in-review")], sub_issues_summary=dict(total=0, completed=0))


def fixture(final=False):
    """Two separately scoped grants. Only the synthetic reviewer advances a draft."""
    line = ("Closes" if final else "Refs") + " #901"
    s = dict(line=line, item=deepcopy(ITEM), base=BASE, head=HEAD, pr=None, attempts={},
             grants={}, calls=[], main_ci=None, checks={}, time=10, stopped=False)
    for action in ("draft", "merge"):
        apply(s["grants"], "record", action, scope(s, action), 10, 100, "simulation." + action)
    return s


def scope(s, action):
    return dict(PIN, action=action, relation=s["line"], pr=902 if action == "merge" else None)


def identity(s):
    return s["base"] == BASE and s["head"] == HEAD


def expected_pr(s):
    return dict(number=902, head=dict(ref=BRANCH, sha=HEAD, repo=dict(full_name=REPO)),
                base=dict(ref="main", sha=BASE, repo=dict(full_name=REPO)),
                draft=True, state="open", body=s["line"], title="Synthetic delivery")


def advance_review(s):
    """Test stimulus only, standing in for independent reviewers and CI."""
    if s["pr"] != expected_pr(s) or s["attempts"].get("draft") != "verified":
        raise ValueError("draft not verified")
    s["pr"].update(draft=False, mergeable=True, mergeable_state="clean",
                   body=(s["line"] + f"\nReview-Head: {HEAD}\nReview-By: synthetic-peer"
                         "\nReview-Result: pass\nReview-Evidence: simulated only, no public PR"
                         f"\nWork-Relay: #901 {HEAD} clear"))
    s["checks"] = dict(pr=902, ci="pass", relay="clear", current=True, discussions=True)


def inspect_attempt(s, action):
    """Reconcile before any retry, including a restart from a serialized snapshot."""
    pr = s["pr"]
    result = "unknown"
    if action == "draft":
        if identity(s) and pr == expected_pr(s):
            result = "verified"
    elif pr and s["base"] == RESULT and pr.get("merged") is True:
        wanted = "closed" if s["line"].startswith("Closes") else "open"
        if (pr.get("merge_sha") != RESULT or pr["head"] != expected_pr(s)["head"]
                or pr.get("state") != "closed" or pr.get("number") != 902
                or s["item"]["state"] != wanted):
            result = "paused"
        elif s["main_ci"] is None:
            result = "await-main-ci"
        else:
            result = "verified" if s["main_ci"] == dict(
                sha=RESULT, name="work-git-policy", result="success") else "paused"
    if result == "paused":
        s["stopped"] = True
    s["attempts"][action] = result
    return result


def submit(s, action, fault=None):
    """Unknown outcomes retain the sole attempt. Never allocate a second one."""
    if action not in ("draft", "merge") or s["stopped"]:
        return "paused"
    if action in s["attempts"]:
        if s["attempts"][action] == "verified":
            return "verified"
        return inspect_attempt(s, action)
    grant = scope(s, action)
    if not identity(s) or not match(s["grants"][action], grant, s["time"]):
        return "blocked"
    if action == "draft":
        if s["pr"] is not None:
            return "exists"
    else:
        if s["attempts"].get("draft") != "verified" or not s["pr"]:
            return "blocked"
        checks = dict(s["checks"], authorized=True)
        try:
            ok = (s["pr"]["body"].splitlines()[0] == s["line"]
                  and not gates(TASK, PIN, s["item"], s["pr"], checks)["blockers"])
        except ERRORS:
            ok = False
        if not ok:
            return "blocked"

    apply(s["grants"], "consume", action, grant, s["time"])
    s["attempts"][action] = "unknown"
    if fault == "before-send":
        return "unknown"
    if fault == "move-head":
        s["head"] = "d" * 40
    s["calls"].append(dict(action=action, expected_head=HEAD))
    # Target-side precondition, independent of the earlier caller check.
    if not identity(s) or fault == "failure":
        s["stopped"] = True
        s["attempts"][action] = "paused"
        return "paused"
    if action == "draft":
        s["pr"] = expected_pr(s)
    else:
        s["pr"].update(state="closed", merged=True, merge_sha=RESULT)
        s["base"] = RESULT
        if s["line"].startswith("Closes"):
            s["item"]["state"] = "closed"
    return "unknown" if fault == "lost" else inspect_attempt(s, action)


def demonstrate():
    outcomes = []
    for final in (False, True):
        s = fixture(final)
        trace = [submit(s, "draft", "lost"), submit(s, "draft")]
        advance_review(s)
        trace += [submit(s, "merge", "lost"), submit(s, "merge")]
        s["main_ci"] = dict(sha=RESULT, name="work-git-policy", result="success")
        trace.append(submit(s, "merge"))
        outcomes.append(dict(line=s["line"], trace=trace, calls=s["calls"], issue=s["item"]["state"]))
    return dict(mode="simulation-only", cases=outcomes)
