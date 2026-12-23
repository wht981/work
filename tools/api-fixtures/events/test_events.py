"""Tests for the #65 simulator: scenario passes, determinism, expected files
and negative tests proving the checkers catch partial writes, wrongly
removed links, cross-target evidence and reads after revocation.

Run with: python3 -I -B -m unittest discover -s tools/api-fixtures/events -v
or:         python3 -I -B tools/api-fixtures/events/cli.py --selftest
"""
import json
import tempfile
import unittest
from pathlib import Path

from cli import check_expected, render_json, run_scenario, scenario_names
from model import ENVELOPE_MAP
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
