import json
import unittest
from unittest.mock import patch

from evidence import CASES, CLIENTS, FAULTS, WRITER, evaluate
from impact import impact
from run import SIMULATIONS, collect, parse_probe, unique
from test_evidence import VERSION, sample


class Driver(unittest.TestCase):
    def test_simulations_repeat_and_detect_one_failure_at_a_time(self):
        cases = list(SIMULATIONS)
        rows = collect(cases, VERSION)
        again = collect(cases, VERSION)
        self.assertEqual(json.dumps(rows, sort_keys=True), json.dumps(again, sort_keys=True))
        self.assertEqual(evaluate(rows, VERSION, cases)["offline"], "partial")
        for row in rows:
            before = row["observed"]
            row["observed"] = row["control"]
            results = evaluate(rows, VERSION, cases)["paths"]
            self.assertEqual([k for k, v in results.items() if v["verdict"] == "fail"], [row["case"]])
            self.assertEqual(results[row["case"]]["errors"], [FAULTS[row["case"]][0]])
            row["observed"] = before

    def test_missing_peer_does_not_get_synthetic_counts(self):
        for client, single in zip(CLIENTS, ("T2", "T3", "T4")):
            cases = list(SIMULATIONS)
            rows = collect(cases, VERSION, [client])
            report = evaluate(rows, VERSION, cases)
            self.assertEqual(report["offline"], "untested")
            self.assertEqual([n for n, v in report["paths"].items() if v["verdict"] == "untested"],
                             [single, "T5"])
            self.assertTrue(all(row["observed"] is None for row in rows if row["case"] in (single, "T5")))

    def test_empty_filtered_or_truncated_cargo_output_cannot_pass(self):
        output = 'D2 {"a":1}\ntest result: ok. 1 passed; 0 failed; 0 ignored;\n'
        self.assertEqual(parse_probe(output), {"a": 1})
        for invalid in ("", output.replace("1 passed", "0 passed"), output * 2,
                        'D2 {"a":1}', output.replace('"a":1', '"a":1,"a":2')):
            with self.assertRaises(ValueError):
                parse_probe(invalid)

    def test_failed_probe_never_substitutes_fixture_or_hides_neighbor(self):
        with patch("run.probe", side_effect=ValueError), patch("run.sys.stderr"):
            selected = ["T1", "T2"]
            rows = collect(selected, VERSION)
            results = evaluate(rows, VERSION, selected)["paths"]
        self.assertEqual(results["T1"]["errors"], ["missing"])
        self.assertEqual(results["T2"]["verdict"], "pass")

    def test_recovery_does_not_clear_pending_writer_failure(self):
        for bad in (None, {}, {**WRITER, "legacy.busy": 0, "wire.sends": 1}):
            rows = sample()
            rows[9]["writer"] = bad
            report = evaluate(rows, VERSION)
            self.assertEqual(report["offline"], "fail")
            self.assertEqual(report["paths"]["T9"]["recovery"], "pass")
            self.assertEqual(report["paths"]["T9"]["writer"]["verdict"], "fail")
            self.assertEqual(report["paths"]["T9"]["errors"], ["pending_writer"])
            self.assertEqual(report["paths"]["T1"]["verdict"], "pass")

    def test_each_chat_write_and_control_is_required_for_every_terminal(self):
        for key in ("thread", "route_id"):
            for terminal in ("succeeded", "failed", "interrupted"):
                for field in ("locked", "attempts", "reservations", "runs", "acquires",
                              "starts", "sends", "released", "other_account"):
                    name = f"{key}.{terminal}.{field}"
                    rows = sample()
                    facts = rows[9]["chat_writer"]
                    facts[name] = 1 - facts[name]
                    report = evaluate(rows, VERSION)
                    self.assertEqual(report["summary"]["pass"], 10)
                    self.assertEqual(report["paths"]["T9"]["errors"], ["pending_chat_writer"])
                    self.assertEqual(report["paths"]["T9"]["chat_writer"]["errors"], [name])

    def test_chat_probe_failure_preserves_legacy_observation(self):
        legacy = {**WRITER, "legacy.busy": 0, "wire.sends": 1}
        with patch("run.probe", side_effect=[CASES["T9"], legacy, ValueError]), patch("run.sys.stderr"):
            rows = collect(["T9"], VERSION)
        result = evaluate(rows, VERSION, ["T9"])["paths"]["T9"]
        self.assertEqual(result["errors"], ["pending_writer", "pending_chat_writer"])
        self.assertEqual(result["writer"]["observed"], legacy)
        self.assertEqual(result["recovery"], "pass")

    def test_rebound_directory_cannot_create_or_confirm_the_original(self):
        rows = collect(["T6"], VERSION)
        facts = rows[0]["observed"]
        self.assertEqual(facts["reopen.object"], "only.txt@B")
        for field in ("workspace.rebound_creates", "reopen.rebound_matches"):
            self.assertEqual(facts[field], 0)
            changed = dict(rows[0], observed={**facts, field: 1})
            self.assertEqual(evaluate([changed], VERSION, ["T6"])["paths"]["T6"]["errors"], [field])

    def test_selection_is_not_confirmation_and_review_rechecks_each_step(self):
        rows = collect(["T7", "T10"], VERSION)
        self.assertEqual(rows[0]["observed"]["scheduler.unconfirmed"], 0)
        for row, key in zip(rows, ("proposal.read_actions", "proposal.invalid")):
            row["observed"][key] = 1
            self.assertIn(key, evaluate([row], VERSION, [row["case"]])["paths"][row["case"]]["errors"])

    def test_invalid_suite_or_untrusted_commands_never_echo_input(self):
        for payload in (None, {}, [None], sample() + [{"case": "T11"}], [{"case": []}]):
            self.assertEqual(evaluate(payload, VERSION)["offline"], "fail")
        with self.assertRaises(ValueError):
            json.loads('{"case":"T1","case":"T2"}', object_pairs_hook=unique)
        rows = sample()
        rows[1]["command"] = "arbitrary-input"
        report = evaluate(rows, VERSION)
        self.assertEqual(report["offline"], "fail")
        self.assertNotIn("arbitrary-input", str(report))


class Changes(unittest.TestCase):
    def test_local_changes_and_union(self):
        for path, expected in [
            ("adapters/acp/src/opencode/mod.rs", [0, 4, 5]),
            ("adapters/acp/src/kimi_code/mod.rs", [0, 3, 5]),
            ("adapters/acp/src/rpc.rs", [0, 3, 4, 5]),
            ("core/src/coordination/domain/bots.rs", [0, 7, 10]),
            ("core/src/project/domain/dependency.rs", [0, 7, 8, 10]),
            ("core/src/delivery/read.rs", [0, 8, 10]),
        ]:
            self.assertEqual(impact([path])["cases"], [f"T{i}" for i in expected])
        self.assertEqual(impact(["adapters/acp/src/opencode/mod.rs", "core/src/delivery/read.rs"])["cases"],
                         ["T0", "T4", "T5", "T8", "T10"])

    def test_unknown_shared_build_and_invalid_paths_require_every_case(self):
        for paths in ([], ["a"], ["core/src/chat/../other"], ["core/src/ledger.rs"],
                      ["runtime/process-pool/Cargo.toml"], ["/abs"], ["tools/runtime-acceptance/run.py"],
                      ["core/src/chat/x", "core/src/lib.rs"]):
            result = impact(paths)
            self.assertTrue(result["full_suite_reasons"])
            self.assertEqual(result["cases"], list(CASES))
