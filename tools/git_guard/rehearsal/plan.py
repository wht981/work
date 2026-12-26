"""Resolve selectors to immutable inputs. Keep merge eligibility out of test results."""
import json
import re
import subprocess
from graphlib import TopologicalSorter

import lifecycle
import relay
import review

from .repository import BRANCH, SHA, read, refs, require

FIELDS = ("number,headRefName,headRefOid,baseRefName,baseRefOid,isCrossRepository,"
          "isDraft,mergeStateStatus,statusCheckRollup,body")


def live():
    # baseRefOid on a behind PR need not be today's main tip.
    tip = read("gh", "api", "repos/wht981/work/branches/main", "--jq", ".commit.sha")
    require(SHA.fullmatch(tip), "无法核实远端主线")
    items = json.loads(read("gh", "pr", "list", "--repo", "wht981/work", "--state", "open",
                            "--base", "main", "--limit", "500", "--json", FIELDS))
    require(len(items) < 500, "PR 列表可能截断")
    require(all(type(p["number"]) is int and SHA.fullmatch(p["headRefOid"]) for p in items),
            "PR 输入无效")
    return tip, {p["number"]: p for p in items}


def work(command):
    try:
        return read("git", "work", *command.split())
    except (OSError, subprocess.SubprocessError):
        return None


def select(branches, prs):
    heads = refs()
    base = heads["main"]
    chosen, omitted, pending = [], [], []
    remote = {}
    if prs:
        try:
            tip, remote = live()
            if tip != base:
                pending.append("remote main differs")
        except (OSError, subprocess.SubprocessError):
            pending.append("remote unavailable")
    for n in dict.fromkeys(prs):
        p = remote.get(n)
        if not p or p["isCrossRepository"] is not False or p["baseRefName"] != "main":
            pending.append(f"PR #{n} unavailable or foreign")
            continue
        chosen.append(dict(branch=p["headRefName"], sha=p["headRefOid"], source="pr", pr=n))
    for branch in dict.fromkeys(branches):
        require(BRANCH.fullmatch(branch), "无效分支")
        if branch not in heads:
            pending.append(f"{branch} unavailable")
            continue
        chosen.append(dict(branch=branch, sha=heads[branch], source="local", pr=None))
    require(len({c["branch"] for c in chosen}) == len(chosen), "同名分支请选择唯一来源")
    for c in chosen:
        require(BRANCH.fullmatch(c["branch"]) and SHA.fullmatch(c["sha"]), "无效候选")
    for n, pr in remote.items():
        if n not in prs and BRANCH.fullmatch(pr["headRefName"]) and not pr["isCrossRepository"]:
            omitted.append(dict(branch=pr["headRefName"], source="pr", pr=n,
                                sha=pr["headRefOid"], reason="not-selected"))
    tasks = work("lifecycle list")
    for line in (tasks or "").splitlines():
        task = json.loads(line)
        branch = task["branch"]
        if task["status"] == "active":
            omitted.append(dict(branch=branch, source="draft", reason="uncommitted-or-active"))
        elif not any(c["branch"] == branch and heads.get(branch) == c["sha"] for c in chosen):
            omitted.append(dict(branch=branch, sha=heads.get(branch), source="local",
                                reason="not-selected"))
    return dict(baseSha=base, candidates=chosen, excluded=omitted, pending=pending,
                coverage=dict(prCatalog=bool(prs), localCatalog=tasks is not None,
                              uncommitted="excluded")), remote


def task_for(db, c):
    branch = c["branch"]
    result = db.call("cat-file", "blob", c["sha"] + ":" + lifecycle.record(branch))
    if result.returncode:
        return None
    try:
        task = json.loads(result.stdout)
        lifecycle.schema(task, branch, ready=True)
        return task
    except (SystemExit, ValueError, TypeError, AttributeError, KeyError):
        return None


def order(db, plan, after):
    items = {c["branch"]: c for c in plan["candidates"]}
    edges = {b: set() for b in items}
    base = plan["baseSha"]
    for rule in after:
        child, _, parent = rule.partition("=")
        require(child in items and parent in items, "依赖双方必须入选")
        edges[child].add(parent)
    tasks = {}
    for branch, c in items.items():
        sha = c["sha"]
        if db.call("cat-file", "-e", sha + "^{commit}").returncode:
            plan["pending"].append(branch + " missing object")
            continue
        task = tasks[branch] = task_for(db, c)
        if not task:
            plan["pending"].append(branch + " missing ready record")
            continue
        for dep in [task["base"], *task["depends"]]:
            if not db.ancestor(dep, base):
                matches = [b for b, other in items.items() if other["sha"] == dep]
                if not matches:
                    plan["pending"].append(branch + " unresolved " + dep)
                edges[branch].update(matches)
        for b, other in items.items():
            if b != branch and sha != other["sha"] and db.ancestor(other["sha"], sha):
                edges[branch].add(b)
    # Feed dependencies in selection order even when Python hash seeds differ.
    graph = {b: [p for p in items if p in deps] for b, deps in edges.items()}
    plan["dependencies"] = graph
    plan["candidates"] = [items[b] for b in TopologicalSorter(graph).static_order()]
    return tasks


def eligibility(db, plan, remote, tasks):
    ledger = work("relay list")
    result = []
    for c in plan["candidates"] + plan["excluded"]:
        if c["source"] != "pr":
            continue
        p = remote[c["pr"]]
        branch, sha = c["branch"], c["sha"]
        task = tasks.get(branch) if c in plan["candidates"] else task_for(db, c)
        gates = dict(draft="blocked" if p["isDraft"] else "clear",
                     main="unknown", ci="unknown", ciProvider="unknown",
                     reviewRecord="missing", independentReview="unknown", relay="unknown",
                     receipt="missing", discussions="unknown", authorization="unknown")
        if not db.call("cat-file", "-e", sha).returncode:
            gates["main"] = "clear" if db.ancestor(plan["baseSha"], sha) else "behind"
        checks = [x for x in p["statusCheckRollup"] or [] if x.get("name") == "work-git-policy"]
        if checks and all(x.get("workflowName") == "Work Git policy" for x in checks):
            states = {x.get("conclusion") or "pending" for x in checks}
            if len(states) == 1:
                gates["ci"] = states.pop()
        body = p["body"] or ""
        if task:
            try:
                review.verify(dict(head={"sha": sha}, body=body), task)
                gates["reviewRecord"] = "format-only"
            except SystemExit:
                if re.search("^Review-", body, re.M):
                    gates["reviewRecord"] = "invalid"
            lines = [s for s in body.splitlines() if s.startswith("Work-Relay:")]
            if lines == [f'Work-Relay: #{task["issue"]} {sha} clear']:
                gates["receipt"] = "format-only"
            if ledger:
                try:
                    relay.gate({"cases": json.loads(ledger)}, branch, sha)
                    gates["relay"] = "snapshot-clear"
                except SystemExit:
                    gates["relay"] = "blocked"
        result.append(dict(pr=c["pr"], sha=sha, mergeState=p["mergeStateStatus"],
                           recommendation="hold", gates=gates))
    return result
