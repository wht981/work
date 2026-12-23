"""Offline design examples. The observer records actual calls to the synthetic ports."""
import json
import unittest
from dataclasses import replace
from pathlib import Path

from rehearsal import Core, Scope, Proof


# #9 chat.js, independently compared with #38 SCENARIOS.md in check_sources.py.
EXPECTED = {
    "ready": (1, 0, "reply"),
    "loading": (0, 0, "blocked"),
    "empty": (0, 0, "blocked"),
    "offline": (0, 0, "blocked"),
    "denied": (0, 0, "blocked"),
    "not-sent": (0, 0, "not-sent"),
    "unknown": (1, 2, "accepted"),
    "revoked": (1, 0, "unknown"),
    "expired": (1, 0, "unknown"),
    "accepted": (1, 0, "accepted"),
}


class Execution(unittest.TestCase):
    def setUp(self):
        self.c = Core()
        self.s = Scope()
        self.c.allow("P", self.s)

    def submit(self, outcome="ack"):
        return self.c.submit("K", self.s, "P", outcome)

    def test_chat(self):
        for case, expected in EXPECTED.items():
            with self.subTest(id="chat." + case):
                c = Core()
                if case != "denied":
                    c.allow("P", self.s)
                if case in ("loading", "empty", "offline"):
                    c.directory = case
                outcome = {"not-sent": "refused", "ready": "ack", "accepted": "ack"}.get(case, "lost")
                result = c.submit("K", self.s, "P", outcome)
                if result == "T1":
                    c = c.reopen()
                    if case == "revoked":
                        c.read = False
                    if case == "expired":
                        c.now = c.deadline
                    if case == "unknown":
                        c.editor = ("B", "新稿", 2, 0)
                        self.assertEqual(c.submit("K", self.s, "P"), "T1")
                        self.assertEqual(c.lookup("Q1", result, Proof(run="other")), "unknown")
                        self.assertEqual(c.lookup("Q1", result, Proof()), "unknown")
                        self.assertEqual(c.lookup("Q2", result, Proof()), "accepted")
                        self.assertEqual(c.calls["query"], [self.s, self.s])
                    if case == "ready":
                        c.observe(Proof(event="reply", phase="succeeded"))
                    c.lookup("Q3", result, Proof())
                    state = c.runs[result].state
                    visible = {"not_sent": "not-sent", "succeeded": "reply"}.get(state, state)
                    self.assertEqual(bool(c.writers), state in ("unknown", "accepted"))
                else:
                    self.assertIn(result, ("denied", "loading", "empty", "offline"))
                    self.assertFalse(c.runs or c.calls["acquire"] or c.calls["start"])
                    visible = "blocked"
                draft = ("B", "新稿", 2, 0) if case == "unknown" else ("W", "半句", 2, 0)
                self.assertEqual(c.editor, draft)
                observed = (len(c.calls["send"]), len(c.calls["query"]), visible)
                self.assertEqual(observed, expected)
                print("chat." + case, *observed)

    def test_no_authority_or_stale_preview(self):
        for field, value in (("revoked", True), ("now", 20), ("version", "D"),
                             ("constrained", False), ("known_api", False)):
            with self.subTest(field=field):
                c = Core()
                c.allow("P", self.s)
                setattr(c, field, value)
                self.assertNotEqual(c.submit("K", self.s, "P"), "T1")
                self.assertFalse(c.runs or any(c.calls.values()))

    def test_not_sent_needs_fresh_grant(self):
        self.assertEqual(self.submit("refused"), "T1")
        c = self.c.reopen()
        self.assertEqual(c.submit("K", self.s, "P"), "T1")
        self.assertEqual(c.runs["T1"].state, "not_sent")
        self.assertFalse(c.writers or c.calls["send"])
        self.assertEqual(c.submit("K2", self.s, "P"), "spent")
        c.allow("P2", self.s)
        self.assertEqual(c.submit("K2", self.s, "P2"), "T2")
        self.assertEqual(c.calls["send"], [self.s])

    def test_crash_after_registration_before_proof(self):
        for point in ("registered", "before_recording_refusal"):
            c = Core()
            c.allow("P", self.s)
            c.submit("K", self.s, "P", point)
            c = c.reopen()
            self.assertEqual(c.runs["T1"].state, "unknown")
            self.assertEqual(c.submit("K", self.s, "P"), "T1")
            c.allow("P2", self.s)
            self.assertEqual(c.submit("K2", self.s, "P2"), "busy")
            self.assertFalse(c.calls["send"] or c.calls["query"])

    def test_id_collision_and_writer(self):
        self.submit("lost")
        for changes in (dict(version="D"), dict(content="other"), dict(budget=9),
                        dict(actor="other"), dict(session="S2"), dict(message_rev=2)):
            self.assertEqual(self.c.submit("K", replace(self.s, **changes), "P"), "conflict")
        for other in (replace(self.s, session="S2"), replace(self.s, step="another")):
            permit = "P-" + other.session + other.step
            self.c.allow(permit, other)
            self.assertEqual(self.c.submit("K2", other, permit), "busy")
        self.assertEqual(self.c.calls["send"], [self.s])

    def test_read_fence_and_query_crash(self):
        self.submit("lost")
        c = self.c
        c.lookup("Q", "T1", Proof(), crash=True)
        c = c.reopen()
        c.lookup("Q", "T1", Proof())
        c.read_only_path = False
        c.lookup("Q2", "T1", Proof())
        self.assertFalse(c.calls["query"])
        self.assertEqual(c.runs["T1"].state, "unknown")

    def test_evidence_cannot_move_between_runs_or_versions(self):
        self.submit("lost")
        for bad in (Proof(account="other"), Proof(session="other"), Proof(version="B"),
                    Proof(evidence=" "), Proof(run="missing")):
            self.assertFalse(self.c.observe(bad))
        self.assertEqual(self.c.runs["T1"].state, "unknown")
        self.assertTrue(self.c.observe(Proof()))
        self.assertFalse(self.c.observe(Proof()))
        self.assertFalse(self.c.observe(Proof(phase="succeeded")))
        self.assertEqual(self.c.runs["T1"].state, "accepted")
        self.assertEqual(len(self.c.events), 1)

    def test_not_sent_contradiction(self):
        self.submit("refused")
        self.assertFalse(self.c.observe(Proof()))
        self.assertEqual(self.c.runs["T1"].state, "not_sent")

    def test_targeted_stop(self):
        self.submit()
        other = replace(self.s, step="another", session="S2")
        self.c.allow("P2", other)
        self.c.submit("K2", other, "P2")
        a, b = self.c.route("T1"), self.c.route("T2")
        self.assertFalse(self.c.stop("T1", b))
        self.assertTrue(self.c.stop("T1", a))
        self.assertFalse(self.c.stop("T1", a))
        self.assertEqual(self.c.calls["stop"], [a])
        self.assertEqual(self.c.runs["T1"].state, "accepted")
        self.assertEqual(len(self.c.writers), 2)
        self.assertTrue(self.c.observe(Proof(event="end", phase="interrupted")))
        self.assertEqual(list(self.c.writers.values()), ["T2"])
        self.assertEqual(self.c.runs["T2"].state, "accepted")
        self.assertFalse(self.c.observe(Proof(event="late")))

    def test_approval_replay_and_generation(self):
        self.submit()
        c = self.c
        a = c.route("T1")
        c.resolve(a, "early")
        self.assertFalse(c.ask(a, "early"))
        self.assertTrue(c.ask(a, "7"))
        self.assertTrue(c.answer(a, "7"))
        self.assertFalse(c.ask(a, "7"))
        self.assertFalse(c.answer(a, "7"))
        self.assertTrue(c.ask(a, "8"))
        c.connection += 1
        new = c.route("T1")
        self.assertTrue(c.ask(new, "8"))
        self.assertFalse(c.answer(a, "8"))
        self.assertFalse(c.stop("T1", a))
        self.assertTrue(c.answer(new, "8"))
        self.assertEqual(c.calls["answer"], [(a, "7"), (new, "8")])

    def test_authority_lost_between_registration_and_send(self):
        self.submit("revoked_during_acquire")
        self.assertEqual(self.c.calls["acquire"], ["T1"])
        self.assertFalse(self.c.calls["send"] or self.c.writers)
        self.assertEqual(self.c.runs["T1"].state, "not_sent")
        self.assertEqual(self.c.spent, {"P"})

    def test_pending_approval_fences_release(self):
        self.submit()
        route = self.c.route("T1")
        self.c.ask(route, "a")
        self.c.observe(Proof(event="end", phase="failed"))
        self.assertTrue(self.c.writers)
        self.assertFalse(self.c.answer(route, "a"))
        self.c.resolve(route, "a")
        self.assertFalse(self.c.writers)

    def review(self):
        self.submit()
        c = self.c
        review = Scope(step="review", session="S2", parent="T1", content="C")
        c.allow("review", review)
        self.assertEqual(c.submit("tool-step", review, "review"), "T2")
        self.assertTrue(c.link_review("call", c.route("T1"), "T2"))
        self.assertFalse(c.return_report("call", "T2", "C", True))
        self.assertTrue(c.observe(Proof(run="T2", session="S2", phase="succeeded", event="report")))
        analyze = Scope(step="analyze", dependency="T2", content="report-C")
        c.allow("analysis", analyze)
        return analyze

    def test_return_lost_then_rule_replayed(self):
        analysis = self.review()
        c = self.c
        self.assertTrue(c.return_report("call", "T2", "C", True, lost=True))
        self.assertEqual(c.returns["call"], "unknown")
        # Even after the original writer is free, an ambiguous return bars a substitute run.
        self.assertTrue(c.observe(Proof(event="end", phase="succeeded")))
        c = c.reopen()
        self.assertFalse(c.writers)
        for trigger in ("rule1", "rule1", "rule2"):
            self.assertFalse(c.return_report("call", "T2", "C", True))
            self.assertEqual(c.analyze(trigger, "call", analysis, "analysis"), "blocked")
        self.assertEqual(c.submit("direct", analysis, "analysis"), "blocked")
        self.assertEqual(c.analyze("rule3", "other", analysis, "analysis"), "invalid_source")
        self.assertEqual(len(c.calls["return"]), 1)
        self.assertEqual(len(c.calls["send"]), 2)
        self.assertEqual(len(c.runs), 2)
        self.assertNotIn("analysis", c.spent)
        self.assertEqual(c.editor, ("W", "半句", 2, 0))

    def test_return_once_without_new_run(self):
        analysis = self.review()
        c = self.c
        self.assertFalse(c.return_report("wrong", "T2", "C", True))
        self.assertFalse(c.return_report("call", "T2", "D", True))
        self.assertFalse(c.return_report("call", "T2", "C", False))
        self.assertTrue(c.return_report("call", "T2", "C", True))
        self.assertFalse(c.return_report("call", "T2", "C", True))
        c.observe(Proof(event="end", phase="succeeded"))
        self.assertEqual(c.analyze("r", "call", analysis, "analysis"), "blocked")
        self.assertEqual((len(c.calls["return"]), len(c.runs)), (1, 2))

    def test_original_ended_before_any_return_rule_can_start_once(self):
        analysis = self.review()
        c = self.c
        self.assertEqual(c.analyze("r", "call", analysis, "analysis"), "blocked")
        c.observe(Proof(event="end", phase="succeeded"))
        self.assertFalse(c.return_report("call", "T2", "C", True))
        self.assertEqual(c.analyze("r", "call", analysis, "analysis", disclosed=False), "blocked")
        self.assertEqual(c.analyze("r", "call", analysis, "analysis"), "T3")
        c = c.reopen()
        self.assertEqual(c.analyze("r", "call", analysis, "analysis"), "T3")
        self.assertEqual(c.analyze("r", "call", replace(analysis, version="D"), "analysis"), "conflict")
        self.assertIsNone(c.runs["T3"].scope.parent)
        self.assertEqual(c.runs["T3"].scope.dependency, "T2")
        self.assertEqual((len(c.calls["return"]), len(c.calls["send"]), len(c.runs)), (0, 3, 3))

    def test_summary_matches_examples(self):
        doc = json.loads(Path(__file__).with_name("contract.json").read_text())
        symbols = doc["exports"]
        self.assertEqual(set(symbols["Run"]["states"]),
                         {"unknown", "accepted", "not_sent", "succeeded", "failed", "interrupted"})
        for permission, actions in {
            "read": ["ReadRun", "ReadExecutionScope"],
            "write": ["RequestExecutionApproval", "RevokeExecutionGrant"],
            "approve": ["DecideExecutionGrant", "AnswerRunApproval"],
            "execute": ["SubmitRun", "StopRun"],
            "external_read": ["ReconcileRun", "ReconcileToolReturn"],
            "disclose": ["ReturnToolResult"],
        }.items():
            for action in actions:
                self.assertEqual(symbols[action]["permission"], permission)
        self.assertEqual(symbols["Receipt"]["fields"]["runId"], "id")

    def test_effects_require_independent_permissions(self):
        c = self.c
        c.can_disclose = False
        self.assertEqual(self.submit(), "denied")
        self.assertFalse(any(c.calls.values()))
        c.can_disclose = True
        self.assertEqual(self.submit(), "T1")
        route = c.route("T1")
        c.ask(route, "9")
        c.can_stop = c.can_approve = False
        self.assertFalse(c.answer(route, "9"))
        self.assertFalse(c.stop("T1", route))
        self.assertFalse(c.calls["stop"] or c.calls["answer"])
        self.assertEqual(c.calls["send"], [self.s])

    def test_query_id_cannot_be_a_dispatch_or_target_another_attempt(self):
        self.submit("lost")
        c = self.c
        self.assertEqual(c.lookup("K", "T1", Proof()), "conflict")
        self.assertEqual(c.lookup("stale", "T1", Proof(), expected=7), "unknown")
        self.assertFalse(c.calls["query"])
        self.assertEqual(c.lookup("Q", "T1", Proof(run="T2")), "unknown")
        other = replace(self.s, step="other", session="S2")
        c.allow("P2", other)
        self.assertEqual(c.submit("Q", other, "P2"), "conflict")
        self.assertEqual(c.submit("K2", other, "P2", "lost"), "T2")
        self.assertEqual(c.lookup("Q", "T2", Proof(run="T2", session="S2")), "conflict")
        self.assertEqual(c.calls["query"], [self.s])
        self.assertEqual([a.state for a in c.runs.values()], ["unknown", "unknown"])

    def test_reconnection_cannot_inherit_waiting_tool(self):
        self.review()
        c = self.c.reopen()
        self.assertFalse(c.return_report("call", "T2", "C", True))
        self.assertFalse(c.link_review("other", c.route("T1"), "T2"))
        self.assertFalse(c.calls["return"])
        self.assertEqual(len(c.runs), 2)

    def test_original_return_only_after_parent_ended(self):
        analysis = self.review()
        c = self.c
        c.return_report("call", "T2", "C", True, lost=True)
        original = c.calls["return"][0]
        c.observe(Proof(event="end", phase="succeeded"))
        c = c.reopen()
        self.assertEqual(c.lookup_return("unsupported", "return-call"), "unknown")
        self.assertFalse(c.calls["return_query"])
        c.return_read_path = True
        self.assertEqual(c.lookup_return("Q1", "return-call", Proof()), "unknown")
        self.assertEqual(c.lookup_return("Q1", "return-call", original), "unknown")
        c.read = False
        self.assertEqual(c.lookup_return("Q2", "return-call", original), "unknown")
        self.assertEqual(c.calls["return_query"], [original])
        self.assertEqual(c.analyze("rule", "call", analysis, "analysis"), "blocked")
        self.assertEqual(len(c.runs), 2)
        self.assertFalse(c.calls["query"] or c.writers)
        self.assertEqual(c.calls["return"], [original])

    def test_return_proof_requires_original_channel_and_version(self):
        self.review()
        c = self.c
        c.return_report("call", "T2", "C", True, lost=True)
        target = c.calls["return"][0]
        c = c.reopen()
        c.return_read_path = True
        new_route = (c.route("T1"), *target[1:])
        self.assertEqual(c.lookup_return("q1", "return-call", new_route), "unknown")
        self.assertEqual(c.lookup_return("q2", "return-call", (*target[:-1], "B")), "unknown")
        self.assertEqual(c.lookup_return("q3", "return-call", target), "received")
        self.assertEqual(c.lookup_return("q4", "return-call"), "received")
        self.assertEqual(c.calls["return_query"], [target] * 3)
        self.assertEqual(c.calls["return"], [target])
        self.assertEqual(c.runs["T1"].state, "accepted")
