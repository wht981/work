"""Tests for the #65 simulator: scenario passes, determinism, expected files
and negative tests proving the checkers catch partial writes, wrongly
removed links, cross-target evidence and reads after revocation.

Run with: python3 -I -B -m unittest discover -s tools/api-fixtures/events -v
or:         python3 -I -B tools/api-fixtures/events/cli.py --selftest
"""
import json
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path

from cli import check_expected, render_json, run_scenario, scenario_names
from model import (ENVELOPE_MAP, Core, Failure, Link, Reader, Row,
                   normalize_event)
from scenarios import DEFAULT_SEED

CONTRACTS = Path(__file__).resolve().parents[3] / "design" / "api" / "domains"


class EnvelopeMapMatchesContracts(unittest.TestCase):
    def test_mapping_table_covers_contract_event_fields(self):
        seen = {}
        exported = {}
        for contract in sorted(CONTRACTS.glob("*/contract.json")):
            doc = json.loads(contract.read_text(encoding="utf-8"))
            for name, spec in doc.get("exports", {}).items():
                if spec.get("kind") == "event":
                    seen.setdefault(name, set()).add(doc["domain"])
                    exported.setdefault(name, spec.get("fields", {}))
            for domain, entries in doc.get("imports", {}).items():
                for name, spec in entries.items():
                    if spec.get("kind") == "event":
                        seen.setdefault(name, set()).add(domain)
        self.assertEqual(set(seen), set(ENVELOPE_MAP))
        for name, (domain, id_field, time_field) in ENVELOPE_MAP.items():
            self.assertIn(domain, seen[name], name)
            fields = exported.get(name)
            self.assertIsNotNone(fields, f"{name} has no owning export")
            self.assertIn(id_field, fields, name)
            present = [f for f in ("occurredAt", "at", "recordedAt") if f in fields]
            self.assertEqual(time_field, present[0] if present else None, name)


class ScenarioPasses(unittest.TestCase):
    def test_all_scenarios_pass(self):
        for name in scenario_names():
            with self.subTest(scenario=name):
                out = run_scenario(name, DEFAULT_SEED)
                self.assertEqual(out["result"], "pass",
                                 json.dumps(out["assertions"], ensure_ascii=False))

    def test_determinism_two_replays_identical(self):
        for name in scenario_names():
            with self.subTest(scenario=name):
                first = render_json(run_scenario(name, DEFAULT_SEED))
                second = render_json(run_scenario(name, DEFAULT_SEED))
                self.assertEqual(first, second)

    def test_expected_files_match(self):
        self.assertEqual(check_expected(), [])

    def test_side_effect_counts_are_explicit(self):
        out = run_scenario("late-evidence-and-receipt", DEFAULT_SEED)
        self.assertEqual(out["sideEffects"].get("dispatches"), 3)
        self.assertEqual(out["sideEffects"].get("external_queries"), 1)
        out = run_scenario("revocation-zero-reads", DEFAULT_SEED)
        self.assertNotIn("external_queries", out["sideEffects"])


class DecisionGuardUnits(unittest.TestCase):
    def setUp(self):
        self.core = Core()
        self.core.grant("view", 1000)
        self.core.grant("evidence", 1000)
        self.point = self.core.register_delivery("del", "C", "doc",
                                                 "auto-test", "auto")
        self.core.link_evidence("req-ev", "ev", "rep", "del", 1, "doc", "C",
                                "auto-test", "auto", "pass")

    def assert_reject(self, reason, op):
        with self.assertRaises(Failure) as ctx:
            op()
        self.assertEqual(str(ctx.exception), reason)

    def test_empty_evidence_basis_rejected(self):
        point = self.core.points[self.point]
        self.assert_reject("no-support",
                           lambda: self.core.record_decision(
                               "req-1", self.point, point.revision, "accept", []))
        # A rejection never touches state or revision.
        self.assertEqual(self.core.points[self.point], point)
        self.assertEqual(self.core.decisions, [])

    def test_unrelated_evidence_basis_rejected(self):
        self.core.link_evidence("req-ev2", "ev-other", "rep2", "del", 2,
                                "doc", "C", "other-criterion", "auto", "pass")
        point = self.core.points[self.point]
        self.assert_reject("no-support",
                           lambda: self.core.record_decision(
                               "req-2", self.point, point.revision, "accept",
                               ["ev", "ev-other"]))
        self.assertEqual(self.core.points[self.point], point)

    def test_terminal_point_rejects_new_request(self):
        decided = self.core.record_decision("req-1", self.point, 1,
                                            "accept", ["ev"])
        self.assertEqual(decided.state, "accepted")
        self.assert_reject("closed",
                           lambda: self.core.record_decision(
                               "req-2", self.point, decided.revision,
                               "accept", ["ev"]))
        self.assert_reject("closed",
                           lambda: self.core.record_decision(
                               "req-3", self.point, decided.revision,
                               "return", [], reason="改判"))
        # Idempotent replay of the same request returns the original outcome.
        replay = self.core.record_decision("req-1", self.point,
                                           decided.revision, "accept", ["ev"])
        self.assertEqual(replay, decided)
        self.assertEqual(len(self.core.decisions), 1)

    def test_correction_must_reference_current_decision(self):
        decided = self.core.record_decision("req-1", self.point, 1,
                                            "accept", ["ev"])
        self.assert_reject("correction-required",
                           lambda: self.core.record_decision(
                               "req-4", self.point, decided.revision,
                               "return", [], reason="理由",
                               supersedes_ids=["dec-99"]))
        corrected = self.core.record_decision("req-5", self.point,
                                              decided.revision, "return", [],
                                              reason="依据不足",
                                              supersedes_ids=["dec-1"])
        self.assertEqual(corrected.state, "returned")
        self.assertEqual(self.core.decisions[-1]["supersedesId"], "dec-1")

    def test_returned_point_never_returned_again_via_correction(self):
        decided = self.core.record_decision("req-1", self.point, 1,
                                            "accept", ["ev"])
        corrected = self.core.record_decision("req-2", self.point,
                                              decided.revision, "return", [],
                                              reason="依据不足",
                                              supersedes_ids=["dec-1"])
        self.assertEqual(corrected.state, "returned")
        history = list(self.core.decisions)
        # Even with a fresh basis and reason, a returned point rejects a
        # second return through the correction path.
        self.assert_reject("closed",
                           lambda: self.core.record_decision(
                               "req-3", self.point, corrected.revision,
                               "return", ["ev"], reason="新理由",
                               supersedes_ids=["dec-2"]))
        point = self.core.points[self.point]
        self.assertEqual((point.state, point.revision),
                         ("returned", corrected.revision))
        self.assertEqual(self.core.decisions, history)
        # The allowed direction still works: corrected to accepted with
        # supporting evidence, a reason and a changed conclusion.
        accepted = self.core.record_decision("req-4", self.point,
                                             corrected.revision, "accept",
                                             ["ev"], reason="补充依据后验收",
                                             supersedes_ids=["dec-2"])
        self.assertEqual(accepted.state, "accepted")
        self.assertEqual(self.core.decisions[-1]["supersedesId"], "dec-2")

    def test_correction_requires_concrete_reason(self):
        decided = self.core.record_decision("req-1", self.point, 1,
                                            "accept", ["ev"])
        # A correction return on an accepted point needs a reason too.
        self.assert_reject("invalid",
                           lambda: self.core.record_decision(
                               "req-c1", self.point, decided.revision,
                               "return", [], reason="  ",
                               supersedes_ids=["dec-1"]))
        corrected = self.core.record_decision("req-2", self.point,
                                              decided.revision, "return", [],
                                              reason="依据不足",
                                              supersedes_ids=["dec-1"])
        # A correction accept with a blank reason is rejected as well.
        for blank in ("", "   "):
            self.assert_reject("invalid",
                               lambda b=blank: self.core.record_decision(
                                   "req-c2", self.point, corrected.revision,
                                   "accept", ["ev"], reason=b,
                                   supersedes_ids=["dec-2"]))
        point = self.core.points[self.point]
        self.assertEqual((point.state, point.revision),
                         ("returned", corrected.revision))
        self.assertEqual(len(self.core.decisions), 2)

    def test_blank_return_reason_rejected(self):
        for blank in ("", "   "):
            self.assert_reject("invalid",
                               lambda b=blank: self.core.record_decision(
                                   "req-r", self.point, 1, "return", [],
                                   reason=b))
        point = self.core.points[self.point]
        self.assertEqual(point.state, "pending")
        self.assertEqual(point.revision, 1)
        self.assertEqual(self.core.decisions, [])


class EnvelopeGuardUnits(unittest.TestCase):
    def test_unknown_event_kind_rejected_not_keyerror(self):
        with self.assertRaises(Failure) as ctx:
            normalize_event("UnknownEvent", "acct", {"eventId": "u1"})
        self.assertEqual(str(ctx.exception), "unsupported")

    def test_foreign_archive_rejected_at_entry(self):
        core = Core()
        envelope = normalize_event("TaskLinkChanged", "acct",
                                   {"eventId": "t1", "revision": 1, "at": 1},
                                   archive="archive-other")
        with self.assertRaises(Failure) as ctx:
            core.publish_envelope(envelope, Row(("Run", "r"), "s", "C", 1, 1))
        self.assertEqual(str(ctx.exception), "foreign-archive")
        self.assertEqual(core.quarantine, [])


class PagingRevocationUnits(unittest.TestCase):
    def test_mid_paging_revocation_zero_external_queries(self):
        core = Core()
        core.grant("view", 1000)
        core.publish("u1", Row(("Run", "a"), "s1", "C", 1, 1))
        core.publish("u2", Row(("Run", "b"), "s2", "C", 1, 2))
        core.publish("u3", Row(("Run", "c"), "s3", "C", 1, 3))
        reader = Reader(core)
        reader.open()
        first = core.page(reader.q, limit=1)
        # The snapshot has following pages: this is a real page cursor.
        self.assertEqual(first.kind, "page")
        queries_before = core.counts.get("external_queries", 0)
        core.revoke("view")
        with self.assertRaises(Failure) as ctx:
            core.page(reader.q, first.cursor, limit=1)
        self.assertEqual(str(ctx.exception), "denied")
        self.assertEqual(core.counts.get("external_queries", 0), queries_before)


class ContradictoryReceiptUnits(unittest.TestCase):
    def test_not_sent_against_accepted_is_quarantined(self):
        core = Core()
        core.grant("view", 1000)
        core.grant("execute", 1000)
        run = core.submit_run("req-t1", "doc", "v1")
        core.record_receipt("rc-1", run.id, "harness", "e1", "accepted",
                            run.revision, 1)
        accepted = core.runs[run.id]
        self.assertEqual(accepted.state, "accepted")
        core.record_receipt("rc-2", run.id, "harness", "e2", "not_sent",
                            accepted.revision, 2)
        self.assertIn("record_receipt:contradiction", core.rejections)
        self.assertTrue(any(item["reason"] == "contradictory-receipt"
                            for item in core.quarantine))
        # The contradiction never overwrites the run or bumps its revision.
        self.assertEqual(core.runs[run.id], accepted)

    def test_corroborating_not_sent_is_not_contradiction(self):
        core = Core()
        core.grant("view", 1000)
        core.grant("execute", 1000)
        run = core.submit_run("req-t1", "doc", "v1")
        core.record_receipt("rc-1", run.id, "harness", "e1", "not_sent",
                            run.revision, 1)
        not_sent = core.runs[run.id]
        self.assertEqual(not_sent.state, "not_sent")
        quarantine_before = len(core.quarantine)
        # A corroborating not_sent under a fresh eventId is a terminal
        # no-op, never a contradiction: no quarantine, no regression, no
        # revision bump.
        core.record_receipt("rc-2", run.id, "harness", "e2", "not_sent",
                            not_sent.revision, 2)
        self.assertEqual(len(core.quarantine), quarantine_before)
        self.assertNotIn("record_receipt:contradiction", core.rejections)
        self.assertIn("record_receipt:terminal", core.rejections)
        self.assertEqual(core.runs[run.id], not_sent)
        # Replaying the same eventId does not inflate counts either.
        core.record_receipt("rc-2", run.id, "harness", "e2", "not_sent",
                            not_sent.revision, 2)
        self.assertEqual(core.runs[run.id], not_sent)
        self.assertEqual(len(core.quarantine), quarantine_before)


class FuzzFindingUnits(unittest.TestCase):
    """Regression tests for the independent fuzz findings F1-F7."""

    def test_f1_registry_never_diverges_or_regresses(self):
        core = Core()
        core.grant("view", 1000)
        link = Link("T", "Chat", "a", "assigned", 2)
        core.seed_link(link)
        notice = dict(taskId="T", targetKind="Chat", targetId="a",
                      eventId="ev-1", revision=2, changeId="x",
                      linked=True, mark="assigned")
        # F1a: a conflicting redelivery (same eventId, new content) is
        # quarantined and must not touch the registry.
        core.link_notice(notice, {link.pair: link})
        conflicting = replace(link, mark="related")
        core.link_notice(notice, {link.pair: conflicting})
        self.assertEqual(core.links[link.pair], link)
        self.assertTrue(any(item["reason"] == "same-event-different-content"
                            for item in core.quarantine))
        self.assertEqual(
            core.current[("TaskLink", "T", "Chat", "a")].summary, "assigned")
        # F1b: a stale snapshot never regresses the registry.
        core2 = Core()
        core2.grant("view", 1000)
        newer = Link("T", "Chat", "a", "assigned", 5)
        core2.seed_link(newer)
        stale = replace(newer, revision=2)
        notice2 = dict(notice, eventId="ev-2", revision=2, changeId="y")
        core2.link_notice(notice2, {newer.pair: stale})
        self.assertEqual(core2.links[newer.pair], newer)
        self.assertEqual(
            core2.current[("TaskLink", "T", "Chat", "a")].revision, 5)
        # Any sequence keeps registry and row projection in lock-step.
        self.assertEqual(
            core2.links[newer.pair].revision,
            core2.current[("TaskLink", "T", "Chat", "a")].revision)

    def test_f1_link_commit_rolls_back_on_conflict(self):
        core = Core()
        core.grant("view", 1000)
        left = Link("T", "Chat", "a", "assigned", 1)
        right = Link("T", "Chat", "b", "related", 1)
        core.seed_link(left)
        core.seed_link(right)
        move = dict(taskId="T", targetKind="Chat", revision=2,
                    changeId="transfer")
        notice_a = dict(move, targetId="a", eventId="a2")
        notice_b = dict(move, targetId="b", eventId="b2", linked=True)
        new_left = replace(left, mark="related", revision=2)
        new_right = replace(right, mark="assigned", revision=2)
        # The b-end event was already applied once; a commit redelivering
        # it with different snapshot content conflicts and must roll the
        # whole batch back instead of committing the a-end alone.
        core.link_notice(notice_b, {right.pair: new_right})
        conflicting_right = replace(right, mark="reviewing", revision=2)
        with self.assertRaises(Failure) as ctx:
            core.link_commit([notice_a, notice_b],
                             {left.pair: new_left,
                              right.pair: conflicting_right})
        self.assertEqual(str(ctx.exception), "conflict")
        self.assertEqual(core.links[left.pair], left)
        self.assertEqual(core.links[right.pair], new_right)
        self.assertEqual(
            core.current[("TaskLink", "T", "Chat", "a")].revision, 1)
        self.assertEqual(
            core.current[("TaskLink", "T", "Chat", "b")].revision, 2)
        self.assertTrue(any(item["reason"] == "same-event-different-content"
                            for item in core.quarantine))

    def test_f2_reconcile_unknown_run_zero_external_queries(self):
        core = Core()
        core.grant("view", 1000)
        core.grant("execute", 1000)
        core.grant("query", 1000)
        run = core.submit_run("req-1", "doc", "v1")
        before = core.counts.get("external_queries", 0)
        with self.assertRaises(Failure) as ctx:
            core.reconcile_run("run-void")
        self.assertEqual(str(ctx.exception), "not-found")
        self.assertEqual(core.counts.get("external_queries", 0), before)
        observed = core.reconcile_run(run.id)
        self.assertEqual(observed.state, "unknown")
        self.assertEqual(core.counts.get("external_queries", 0), before + 1)

    def test_f3_acceptance_after_not_sent_quarantined(self):
        core = Core()
        core.grant("view", 1000)
        core.grant("execute", 1000)
        run = core.submit_run("req-1", "doc", "v1")
        core.record_receipt("rc-1", run.id, "harness", "e1", "not_sent",
                            run.revision, 1)
        not_sent = core.runs[run.id]
        self.assertEqual(not_sent.state, "not_sent")
        core.record_receipt("rc-2", run.id, "harness", "e2", "accepted",
                            not_sent.revision, 2)
        self.assertIn("record_receipt:contradiction", core.rejections)
        self.assertTrue(any(item["reason"] == "contradictory-receipt"
                            for item in core.quarantine))
        self.assertEqual(core.runs[run.id], not_sent)

    def test_f4_unknown_run_receipt_quarantined_redelivery_applies(self):
        core = Core()
        core.grant("view", 1000)
        core.grant("execute", 1000)
        core.record_receipt("rc-1", "run-1", "harness", "e1", "accepted",
                            1, 1)
        unknown = [item for item in core.quarantine
                   if item["reason"] == "unknown-run"]
        self.assertEqual(len(unknown), 1)
        self.assertEqual(unknown[0]["receipt"]["runId"], "run-1")
        # A redelivery before registration dedups the quarantine entry.
        core.record_receipt("rc-1", "run-1", "harness", "e1", "accepted",
                            1, 1)
        self.assertEqual(len([i for i in core.quarantine
                              if i["reason"] == "unknown-run"]), 1)
        # Once the run exists the redelivered receipt applies: the early
        # delivery never consumed the dedup key.
        run = core.submit_run("req-1", "doc", "v1")
        core.record_receipt("rc-1", run.id, "harness", "e1", "accepted",
                            1, 1)
        self.assertEqual(core.runs[run.id].state, "accepted")
        self.assertIn("rc-1", core.receipts)

    def test_f5_dedup_content_includes_observed_time(self):
        core = Core()
        core.grant("view", 1000)
        core.grant("execute", 1000)
        run = core.submit_run("req-1", "doc", "v1")
        core.record_receipt("rc-1", run.id, "harness", "e1", "accepted",
                            1, 100)
        # Same eventId, different source observation time: conflict.
        core.record_receipt("rc-1", run.id, "harness", "e1", "accepted",
                            1, 200)
        self.assertIn("record_receipt:conflict", core.rejections)
        self.assertTrue(any(item["reason"] == "receipt-conflict"
                            for item in core.quarantine))
        # Identical content (including observed) replays idempotently.
        quarantine_before = len(core.quarantine)
        core.record_receipt("rc-1", run.id, "harness", "e1", "accepted",
                            1, 100)
        self.assertEqual(len(core.quarantine), quarantine_before)
        self.assertEqual(core.runs[run.id].state, "accepted")

    def test_f6_link_notice_missing_fields_controlled_rejection(self):
        core = Core()
        core.grant("view", 1000)
        link = Link("T", "Chat", "a", "assigned", 1)
        core.seed_link(link)
        log_before = len(core.log)
        bad = dict(taskId="T", targetKind="Chat", targetId="a",
                   eventId="ev-3", changeId="z", linked=True)
        with self.assertRaises(Failure) as ctx:
            core.link_notice(bad, {link.pair: link})
        self.assertEqual(str(ctx.exception), "unsupported")
        # Mistyped revision and malformed commit input are controlled too.
        with self.assertRaises(Failure):
            core.link_notice(dict(bad, revision="1"), {link.pair: link})
        with self.assertRaises(Failure):
            core.link_commit("not-a-list", {link.pair: link})
        self.assertEqual(core.links[link.pair], link)
        self.assertEqual(len(core.log), log_before)
        self.assertEqual(core.counts.get("external_queries", 0), 0)

    def test_f7_record_decision_malformed_types_controlled_rejection(self):
        core = Core()
        core.grant("view", 1000)
        core.grant("evidence", 1000)
        point = core.register_delivery("del", "C", "doc", "auto-test", "auto")
        core.link_evidence("req-ev", "ev", "rep", "del", 1, "doc", "C",
                           "auto-test", "auto", "pass")
        before = core.points[point]
        malformed = [
            dict(evidence_ids=None),
            dict(evidence_ids="ev"),
            dict(evidence_ids=["ev", 1]),
            dict(evidence_ids=True),
            dict(action=None),
            dict(action=1),
            dict(reason=1),
            dict(supersedes_ids="dec-1"),
            dict(supersedes_ids=[1]),
        ]
        for index, override in enumerate(malformed):
            kwargs = dict(request_id=f"req-m{index}", point_id=point,
                          expected_revision=1, action="accept",
                          evidence_ids=["ev"], reason="", supersedes_ids=None)
            kwargs.update(override)
            with self.assertRaises(Failure) as ctx:
                core.record_decision(**kwargs)
            self.assertEqual(str(ctx.exception), "invalid")
        self.assertEqual(core.points[point], before)
        self.assertEqual(core.decisions, [])


class NegativeCheckerCatchesBug(unittest.TestCase):
    def assert_bug_caught(self, scenario, bug, assertion_name):
        out = run_scenario(scenario, DEFAULT_SEED, bugs={bug})
        self.assertEqual(out["result"], "fail",
                         f"checker missed injected bug {bug} in {scenario}")
        failing = {a["name"] for a in out["assertions"] if not a["ok"]}
        self.assertTrue(any(name.startswith(assertion_name) for name in failing),
                        f"expected a failing {assertion_name!r} assertion, got {failing}")

    def test_partial_write_caught(self):
        # Rows committed without cursor/position must trip the consistency
        # checker and the final-state assertions.
        out = run_scenario("out-of-order-batches", DEFAULT_SEED,
                           bugs={"partial-write"})
        self.assertEqual(out["result"], "fail")
        failing = {a["name"] for a in out["assertions"] if not a["ok"]}
        self.assertIn("consistency:rows-mismatch", failing)

    def test_inferred_unbind_caught(self):
        # Inferring unbind from a missing linked/mark must be caught: the
        # relation would vanish without any snapshot confirmation.
        self.assert_bug_caught("link-pair-snapshot-required", "infer-unbind",
                               "missing-fields-never-unbind")

    def test_cross_target_evidence_caught(self):
        # Accepting C with evidence recorded for another target must fail
        # the scenario assertion.
        self.assert_bug_caught("same-version-different-target",
                               "cross-target-evidence", "cross-target-evidence-rejected")

    def test_read_after_revoke_caught(self):
        # A revoked grant that still reads must fail the denial assertions.
        self.assert_bug_caught("revocation-zero-reads", "read-after-revoke",
                               "pending-batch-after-revoke-denied")

    def test_empty_basis_accept_caught(self):
        # Accepting on an empty evidence basis must fail the scenario guard.
        self.assert_bug_caught("decision-guards", "empty-basis",
                               "empty-evidence-rejected")

    def test_reopened_terminal_point_caught(self):
        # Re-deciding a terminal point with a new request must fail.
        self.assert_bug_caught("decision-guards", "reopen-terminal",
                               "accepted-reject-second-accept")

    def test_blank_return_reason_caught(self):
        # A return without a concrete reason must fail the guard.
        self.assert_bug_caught("decision-guards", "blank-reason",
                               "blank-return-reason-rejected")

    def test_foreign_archive_fold_caught(self):
        # Silently folding a foreign archive into the local dedup namespace
        # must fail the entry-point rejection assertion.
        self.assert_bug_caught("envelope-source-normalization",
                               "fold-foreign-archive", "foreign-archive-rejected")

    def test_contradiction_overwrite_caught(self):
        # Overwriting an accepted run with a contradictory not_sent receipt
        # must fail the isolation assertions.
        self.assert_bug_caught("late-evidence-and-receipt",
                               "overwrite-contradiction",
                               "contradiction-never-overwrites")

    def test_tampered_expected_file_caught(self):
        name = "duplicate-replay-idempotent"
        tampered = json.loads(render_json(run_scenario(name, DEFAULT_SEED)))
        tampered["sideEffects"]["batch_reads"] = tampered["sideEffects"].get("batch_reads", 0) + 1
        with tempfile.TemporaryDirectory() as tmp:
            for other in scenario_names():
                payload = (render_json(tampered) if other == name else
                           render_json(run_scenario(other, DEFAULT_SEED)))
                (Path(tmp) / f"{other}.json").write_text(payload, encoding="utf-8")
            mismatches = check_expected(expected_dir=tmp)
        self.assertEqual(mismatches, [(name, "content-mismatch")])


if __name__ == "__main__":
    unittest.main(verbosity=2)
