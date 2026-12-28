"""Measure output size and replay recorded job timing. No network or real credentials."""
from datetime import datetime
import json
from pathlib import Path

from .brief import guide, render
from .risk import ROOT


def seconds(iso):
    return int(datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp())


def totals(jobs):
    intervals = sorted((seconds(j["started"]), seconds(j["finished"])) for j in jobs)
    finish = elapsed = total = 0
    for start, end in intervals:
        total += end - start
        elapsed += max(0, end - max(start, finish))
        finish = max(finish, end)
    return dict(full_jobs=len(jobs), runner_seconds=total, busy_seconds=elapsed)


def measure():
    sample = json.loads(Path(__file__).with_name("sample.json").read_text())
    rows = sample["tasks"]
    jobs = sample["ci"]
    # #169 changes the policy itself. All historical jobs lack receipts.
    # This is an upper bound, not permission to accept any historical result.
    possible, seen = [], set()
    for job in jobs:
        identity = job["pr"], job["head"]
        if job["event"] == "push" or job["pr"] == 169 or identity not in seen:
            possible.append(job)
        seen.add(identity)
    waits = totals([dict(j, started=j["requested"]) for j in jobs])
    return dict(wait_seconds=waits["busy_seconds"], records=len(rows), original_chars=sum(row["original_chars"] for row in rows),
                brief_chars=len(render(rows)) + 1, guide_chars=len((ROOT / "AGENTS.md").read_text()) +
                len(guide("auto", ["docs/readme.md"])) + 1,
                actual=totals(jobs), simulated_best_case=totals(possible),
                per_pr={i: totals([j for j in jobs if j["pr"] == i]) for i in (169, 170, 171, 172)})
