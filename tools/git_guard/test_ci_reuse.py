from datetime import datetime, timezone
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from flow import ci_reuse as ci

WORKFLOW = Path(__file__).resolve().parents[2] / ci.WORKFLOW


class Proof(unittest.TestCase):
    def setUp(self):
        self.ctx = dict(head="a"*40, base="b"*40, branch="feature/6-test", tree="c"*40,
                        pr=20, rules="x", locks="y")
        self.key = ci.key(self.ctx, "image")
        self.run = dict(id=20, workflow_id=72, path=ci.WORKFLOW, event="pull_request", run_attempt=1,
                        status="completed", conclusion="success", head_sha=self.ctx["head"],
                        head_branch=self.ctx["branch"], repository=dict(full_name=ci.REPO),
                        head_repository=dict(full_name=ci.REPO),
                        updated_at=datetime.now(timezone.utc).isoformat(),
                        pull_requests=[dict(number=20, base=dict(sha=self.ctx["base"]),
                                            head=dict(sha=self.ctx["head"]))])
        self.job = dict(name="work-full-" + self.key, run_id=20, run_attempt=1, status="completed",
                        conclusion="success", head_sha=self.ctx["head"],
                        steps=[dict(name=n, conclusion="success") for n in (ci.MARK, *ci.FULL)])

    def test_reuse_and_invalidation(self):
        def find(run, job, ctx=None, tools="image"):
            ctx = ctx or self.ctx
            with patch.object(ci, "api", side_effect=[
                    dict(path=ci.WORKFLOW, id=72, state="active"),
                    dict(total_count=1, workflow_runs=[run]), dict(total_count=3, jobs=[
                        dict(self.job, name="metadata"), dict(self.job, name="work-git-policy"), job])]):
                return ci.find(ctx, ci.key(ctx, tools), 21)
        self.assertEqual(find(self.run, self.job), 20)
        for k in self.ctx:
            self.assertIsNone(find(self.run, self.job, {**self.ctx, k: "changed"}))
        self.assertIsNone(find(self.run, self.job, tools="other"))
        for k, v in [("workflow_id", 1), ("path", "other"), ("head_repository", {"full_name": "fork"}),
                     ("run_attempt", 2), ("pull_requests", []), ("id", 22), ("status", "queued"),
                     ("updated_at", "2000-01-01T00:00:00Z"), ("event", "push"), ("conclusion", "failure")]:
            self.assertIsNone(find({**self.run, k: v}, self.job))
        for k, v in [("conclusion", "skipped"), ("run_id", 111), ("run_attempt", 2),
                     ("steps", self.job["steps"][1:]), ("steps", self.job["steps"][:-1]),
                     ("steps", self.job["steps"] + [dict(name="extra", conclusion="failure")])]:
            self.assertIsNone(find(self.run, {**self.job, k: v}))

    def test_merge_context_and_policy_changes(self):
        repo = dict(full_name=ci.REPO)
        base = dict(sha=self.ctx["base"], ref="main", repo=repo)
        head = dict(sha=self.ctx["head"], ref=self.ctx["branch"], repo=repo)
        event = dict(action="edited", pull_request=dict(number=20, base=base, head=head))
        parents = base["sha"] + " " + head["sha"]
        with patch.dict(os.environ, GITHUB_EVENT_NAME="pull_request", GITHUB_REPOSITORY=ci.REPO,
                        GITHUB_SHA="d"*40), patch.object(ci, "output") as read:
            read.side_effect = [parents, "d"*40, "", "", self.ctx["tree"], "y", "x"]
            self.assertEqual(ci.context(event), dict(self.ctx, repo=ci.REPO))
            for outputs in ([parents[::-1]], [parents, "e"*40], [parents, "d"*40, "AGENTS.md"],
                            [parents, "d"*40, "", ci.WORKFLOW]):
                read.side_effect = outputs
                with self.assertRaises(ValueError):
                    ci.context(event)
            head["repo"] = dict(full_name="fork/work")
            with self.assertRaises(ValueError):
                ci.context(event)

    def test_reused_job_cannot_be_its_own_proof(self):
        history = dict(path=ci.WORKFLOW, id=72, state="active")
        second = dict(self.run, id=21)
        jobs = [dict(self.job, name="metadata"), dict(self.job, name="work-git-policy"), self.job]
        reused = [dict(j, run_id=21) for j in jobs]
        reused[-1]["name"] = "work-reused-" + self.key
        for older in ([], [self.run]):
            responses = [history, dict(total_count=1+len(older), workflow_runs=[second]+older),
                         dict(total_count=3, jobs=reused), dict(total_count=3, jobs=jobs)]
            with patch.object(ci, "api", side_effect=responses):
                self.assertEqual(ci.find(self.ctx, self.key, 22), 20 if older else None)

    def test_incomplete_or_conflicting_jobs(self):
        meta = dict(self.job, name="metadata")
        gate = dict(self.job, name="work-git-policy")
        for bad in ([self.job], [meta, self.job], [gate, self.job], [meta, self.job, meta],
                    [meta, self.job, dict(gate, conclusion="failure")],
                    [meta, self.job, dict(gate, run_id=21)],
                    [dict(meta, status="queued"), self.job, gate]):
            jobs = dict(total_count=len(bad), jobs=bad)
            self.assertEqual(ci.verified(jobs, self.run, self.key), "invalid")

    def test_unavailable_and_retry_never_reuse(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            (path/"event").write_text("{}")
            env = dict(GITHUB_OUTPUT=str(path/"out"), GITHUB_EVENT_PATH=str(path/"event"), GITHUB_RUN_ID="21")
            for attempt in ("1", "2"):
                with patch.dict(os.environ, **env, GITHUB_RUN_ATTEMPT=attempt), \
                     patch.object(ci, "context", return_value=self.ctx), \
                     patch.object(ci, "fingerprint", return_value="image"), \
                     patch.object(ci, "find", side_effect=OSError()) as lookup:
                    ci.main("lookup")
                    self.assertEqual(lookup.call_count, int(attempt == "1"))
                    self.assertIn("reuse=no", (path/"out").read_text())
                    self.assertNotIn("reuse=yes", (path/"out").read_text())

    def test_required_check_fail_closed(self):
        text = WORKFLOW.read_text()
        self.assertEqual(text.count("name: work-git-policy\n"), 1)
        self.assertIn("cancel-in-progress: false", text)
        self.assertIn("if: always()", text)
        self.assertIn('review.py"', text.split("\n  validation:")[0])
        self.assertNotIn("GH_TOKEN:", text.split("\n  validation:")[1])
        for step in (ci.MARK, *ci.FULL):
            self.assertIn("name: " + step + "\n", text)
        gate = text.rsplit("run: |", 1)[1]
        for meta in ("success", "failure", "cancelled", "skipped"):
            for code in ("success", "failure", "skipped", "cancelled"):
                result = subprocess.run(["sh", "-c", gate], env=dict(METADATA=meta, CODE=code))
                self.assertEqual(result.returncode == 0, meta == code == "success")

        script = text.split("id: plan", 1)[1].split("run: |", 1)[1].split("      - uses:", 1)[0]
        for event, reuse, key, expected in [("pull_request", "yes", self.key, "reuse"),
                                           ("pull_request", "yes", "bad", "full"),
                                           ("push", "yes", self.key, "full"),
                                           ("pull_request", "no", self.key, "full")]:
            with tempfile.TemporaryDirectory() as tmp:
                dest = Path(tmp) / "outputs"
                r = subprocess.run(["bash", "-eo", "pipefail", "-c", script], env=dict(
                    GITHUB_EVENT_NAME=event, GITHUB_OUTPUT=str(dest), REUSE=reuse, KEY=key))
                outcome = "failed" if r.returncode else "reuse" if dest.exists() else "full"
                self.assertEqual(expected, outcome)
