"""Offline queue checks. Only local fixtures and in-memory targets are used."""
import json
from pathlib import Path
import unittest
from unittest.mock import patch

from flow.queue import batches
from flow.queue import simulation as sim


class QueueOrder(unittest.TestCase):
    def test_multi_parent_and_independent(self):
        graph = dict(a=[], b=["a"], c=["a"], d=["b", "c"], e=[])
        self.assertEqual(batches(graph), [["a", "e"], ["b", "c"], ["d"]])
        graph["a"] = ["d"]
        with self.assertRaises(ValueError):
            batches(graph)


class RehearsalProof(unittest.TestCase):
    """Use #122's disposable Git fixture. No project checkout or application."""
    def setUp(self):
        import test_rehearsal
        self.fx = test_rehearsal.Rehearsal()
        self.addCleanup(self.fx.doCleanups)
        self.fx.setUp()
        self.names = [self.fx.a, self.fx.b]

    def snapshot(self, names=None, **kwargs):
        from flow.queue import inspect
        return inspect(names or self.names, kwargs.get("after", []), self.fx.state,
                       kwargs.get("online", False), {})

    def run_checks(self, codes):
        from rehearsal import validation
        tree = self.fx.run_plan(*self.names, force=True)["treeSha"]
        with patch.object(validation, "run_command", side_effect=codes):
            return self.fx.run_plan(*self.names, trusted=tree, force=True)

    def test_exact_replay_changed_order_and_dependency(self):
        self.run_checks([0]*5)
        refs = self.fx.git("show-ref")
        output = self.snapshot()
        self.assertEqual(output["waves"], [self.names])
        self.assertEqual(output["rehearsal"], "passed")
        self.assertIsNone(output["nextCandidate"])
        self.assertIn("offline", output["rows"][0]["blockers"])
        self.assertEqual(self.snapshot(self.names[::-1])["rehearsal"], "stale")
        output = self.snapshot(after=[self.fx.b+"="+self.fx.a])
        self.assertEqual(output["rehearsal"], "stale")
        self.assertEqual(output["waves"], [[self.fx.a], [self.fx.b]])
        self.assertEqual(refs, self.fx.git("show-ref"))

    def test_head_main_and_incomplete_evidence(self):
        self.fx.run_plan(*self.names)
        self.assertEqual(self.snapshot()["rehearsal"], "incomplete")
        self.run_checks([0]*5)
        tip = self.fx.git("rev-parse", "HEAD")
        Path("later").write_text("v2")
        self.fx.commit()
        self.assertEqual(self.snapshot()["rehearsal"], "stale")
        self.fx.git("switch", "-q", "main")
        self.fx.git("branch", "-f", self.fx.b, tip)
        Path("main-only").write_text("later")
        self.fx.commit()
        self.assertEqual(self.snapshot()["rehearsal"], "stale")
        (self.fx.state / "report.json").write_text("{}")
        self.assertEqual(self.snapshot()["rehearsal"], "unknown")

    def test_text_conflict(self):
        self.names[1] = "test/3-conflict"
        self.fx.candidate(self.names[1], "left", "different")
        self.fx.run_plan(*self.names)
        self.assertEqual(self.snapshot()["rehearsal"], "text")

    def test_failure_categories(self):
        from rehearsal import store
        result = self.run_checks([0, 0, 1])
        self.assertEqual(self.snapshot()["rehearsal"], "compile")
        for name, category in [("install", "install"), ("contract", "contract"),
                               ("cross-module", "behavior"), ("regression", "behavior")]:
            result["checks"][-1]["name"] = name
            store.save(self.fx.state, result)
            observed = self.snapshot()
            self.assertEqual(observed["rehearsal"], category)
            self.assertIsNone(observed["nextCandidate"])

    def test_serial_even_for_parallel_wave(self):
        self.run_checks([0]*5)
        with patch("flow.queue.examine", return_value=None,
                   side_effect=lambda *args: dict(blockers={})):
            self.assertEqual(self.snapshot(online=True)["nextCandidate"], self.fx.a)
        with patch("flow.queue.examine", side_effect=[dict(blockers={"draft": "A"}), dict(blockers={})]):
            self.assertIsNone(self.snapshot(online=True)["nextCandidate"])


def opened(final=False):
    s = sim.fixture(final)
    assert sim.submit(s, "draft") == "verified"
    sim.advance_review(s)
    return s


class GateChecks(unittest.TestCase):
    def test_full_and_missing_or_stale_gates(self):
        def check(s):
            return sim.gates(sim.TASK, sim.PIN, s["item"], s["pr"], s["checks"])["blockers"]
        s = opened()
        s["checks"]["authorized"] = True
        self.assertEqual(check(s), {})
        for key in ("current", "pr", "ci", "relay", "discussions", "authorized"):
            clone = json.loads(json.dumps(s))
            del clone["checks"][key]
            self.assertTrue(check(clone), key)
        for side, field, value in (("head", "sha", sim.BASE), ("base", "sha", sim.HEAD),
                                   ("head", "ref", "chore/901-sibling"),
                                   ("head", "repo", {"full_name": "fork/work"})):
            clone = json.loads(json.dumps(s))
            clone["pr"][side][field] = value
            self.assertIn("pr-binding", check(clone))
        for before, after in (("synthetic-peer", sim.TASK["owner"]), ("pass", "fail"),
                              (sim.HEAD, sim.BASE), ("clear", "blocked")):
            clone = json.loads(json.dumps(s))
            clone["pr"]["body"] = clone["pr"]["body"].replace(before, after)
            self.assertTrue(check(clone))
        s["pr"]["draft"] = True
        self.assertIn("draft", check(s))

    def test_discussions_must_cover_every_thread_on_same_pr(self):
        from flow.queue import checks
        def read(total, more, resolved, head=sim.HEAD):
            data = dict(headRefOid=head, baseRefOid=sim.BASE, reviewDecision=None,
                        reviewThreads=dict(totalCount=total, pageInfo=dict(hasNextPage=more),
                                           nodes=[dict(isResolved=resolved)]))
            doc = dict(data=dict(repository=dict(pullRequest=data)))
            with patch.object(checks, "run", return_value=json.dumps(doc).encode()):
                return checks.discussions(902, sim.HEAD, sim.BASE)
        self.assertTrue(read(1, False, True))
        self.assertFalse(read(2, False, True))
        self.assertFalse(read(1, True, True))
        self.assertFalse(read(1, False, False))
        self.assertFalse(read(1, False, True, sim.BASE))

    def test_grant_expired_scope_changed_and_missing(self):
        for key, bad in (("expires", 9), ("state", "consumed"), ("scope", {})):
            s = opened()
            s["grants"]["merge"][key] = bad
            self.assertEqual(sim.submit(s, "merge"), "blocked")
            self.assertEqual(len(s["calls"]), 1)
        s = opened(True)
        s["item"]["sub_issues_summary"]["total"] = 1
        self.assertEqual(sim.submit(s, "merge"), "blocked")

    def test_pr_delivery_identity_and_issue_blocker(self):
        for change in ("wrong-issue", "blocked", "owner", "changed-delivery"):
            s = opened()
            if change == "wrong-issue":
                s["item"]["number"] += 1
            elif change == "blocked":
                s["item"]["issue_dependencies_summary"]["blocked_by"] = 1
            elif change == "owner":
                s["pr"]["body"] = s["pr"]["body"].replace("synthetic-peer", sim.TASK["owner"])
            else:
                s["pr"]["body"] = s["pr"]["body"].replace("Refs", "Closes")
            self.assertEqual(sim.submit(s, "merge"), "blocked")
            self.assertEqual(s["grants"]["merge"]["state"], "recorded")
            self.assertEqual(len(s["calls"]), 1)

    def test_ci_provider_not_inferred_from_pr_status(self):
        from flow.queue import checks
        with patch.object(checks.lifecycle, "dependencies"), patch.object(checks, "ancestor", return_value=True), \
                patch.object(checks, "api", return_value=sim.ITEM), \
                patch.object(checks.evidence, "remote", return_value=dict(pr=None, ci="unknown")):
            state = checks.examine(sim.TASK, sim.BRANCH, sim.HEAD, sim.BASE, True, None)
        self.assertIn("pr-missing-or-unknown", state["blockers"])


class SimulatedIntegration(unittest.TestCase):
    def test_timeout_restart_no_replay_and_final_vs_partial(self):
        for final in (False, True):
            s = sim.fixture(final)
            for action in ("draft", "merge"):
                self.assertEqual(sim.submit(s, action, "lost"), "unknown")
                s = json.loads(json.dumps(s))
                expected = "verified" if action == "draft" else "await-main-ci"
                self.assertEqual(sim.submit(s, action), expected)
                if action == "draft":
                    sim.advance_review(s)
            s["main_ci"] = dict(sha=sim.RESULT, name="work-git-policy", result="success")
            self.assertEqual(sim.submit(s, "merge"), "verified")
            self.assertEqual(s["item"]["state"], "closed" if final else "open")
            self.assertEqual(s["calls"], [dict(action=a, expected_head=sim.HEAD) for a in ("draft", "merge")])

    def test_unknown_before_send_and_existing_draft(self):
        s = sim.fixture()
        s["pr"] = sim.expected_pr(s)
        self.assertEqual(sim.submit(s, "draft"), "exists")
        self.assertEqual(s["calls"], [])
        s = opened()
        self.assertEqual(sim.submit(s, "merge", "before-send"), "unknown")
        self.assertEqual(sim.submit(s, "merge"), "unknown")
        self.assertEqual(len(s["calls"]), 1)

    def test_pause_on_target_refusal_ci_or_status_mismatch(self):
        for fault in ("failure", "move-head"):
            s = opened()
            self.assertEqual(sim.submit(s, "merge", fault), "paused")
            self.assertEqual(s["base"], sim.BASE)
            self.assertEqual(sim.submit(s, "merge"), "paused")
            self.assertEqual(len(s["calls"]), 2)
        for issue, sha, state in (("open", sim.RESULT, "success"),
                                  ("closed", sim.RESULT, "failure"), ("closed", sim.HEAD, "success")):
            s = opened(True)
            sim.submit(s, "merge")
            s["main_ci"] = dict(sha=sha, result=state, name="work-git-policy")
            s["item"]["state"] = issue
            self.assertEqual(sim.submit(s, "merge"), "paused")
            self.assertEqual(len(s["calls"]), 2)
