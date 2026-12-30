"""Corrupt just one fact at a time. No external executable is used here."""
import copy
import unittest

import run

GOOD = """running 2 tests
test h1_normal ... ok
test h1_reject ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
"""


class Evidence(unittest.TestCase):
    def test_actual_names_counts_and_exit_must_match(self):
        self.assertEqual(run.parse("H1", GOOD, 0), {"h1_normal": "ok", "h1_reject": "ok"})
        for text in (GOOD * 2, "", GOOD.replace("h1_reject", "h1_normal"),
                     GOOD.replace("h1", "h2"), GOOD.replace("2 passed", "0 passed"),
                     GOOD + "test extra ... ignored\n",
                     GOOD.replace("0 ignored", "1 ignored"), GOOD.split("test result")[0]):
            with self.assertRaises(ValueError):
                run.parse("H1", text, 0)
        with self.assertRaises(ValueError):
            run.parse("H1", GOOD, 101)

    def test_red_is_not_a_pass_or_an_absent_run(self):
        bad = GOOD.replace("reject ... ok", "reject ... FAILED").replace("ok. 2 passed; 0 failed",
                                                                          "FAILED. 1 passed; 1 failed")
        self.assertEqual(run.parse("H1", bad, 101)["h1_reject"], "FAILED")
        with self.assertRaises(ValueError):
            run.parse("H1", bad, 0)

    def test_verification_compares_to_independent_rerun(self):
        expected = run.report("a"*40, run.BASE, {"H1": run.parse("H1", GOOD, 0)})
        run.compare(expected, run.encode(expected))
        for key, value in [("candidate", "b"*40), ("suite", "c"*40), ("tests", True),
                           ("tests", 0), ("packages", {}), ("clients", {})]:
            changed = copy.deepcopy(expected)
            changed[key] = value
            with self.assertRaises(ValueError):
                run.compare(expected, run.encode(changed))
        with self.assertRaises(ValueError):
            run.compare(expected, '{"tests": 2,' + run.encode(expected)[1:])

    def test_candidate_must_supply_the_feature_cases(self):
        with self.assertRaises(ValueError):
            run.parse("H1", GOOD, 0, "c"*40)
        for sha, count in [(run.BASE, 24), ("c"*40, 30)]:
            names = [n for line in run.CASES for n in run.names_for(line, sha)]
            self.assertEqual(len(names), count)
            self.assertEqual(len(set(names)), count)

    def test_partial_matrix_does_not_count_as_execution(self):
        report = run.report("a"*40, run.BASE, {"H1": run.parse("H1", GOOD, 0)})
        self.assertEqual(report["clients"]["Codex"]["handshake"], "pass")
        self.assertEqual(report["clients"]["OpenCode"]["handshake"], "untested")
        for client in report["clients"].values():
            self.assertEqual(client["execution"], "untested")
            self.assertEqual(client["real"], "untested")

    def test_cross_version_failures_survive_passing_controls(self):
        from cross_version import summarize
        rows = {"H6": {"control": "ok"}, "first_poll": {"previous": "FAILED"}}
        result = summarize(rows, 2)
        self.assertEqual((result["tests"], result["failed"], result["offline"]), (2, 1, "fail"))
        for partial in ({}, {"H6": rows["H6"]}, {**rows, "first_poll": {"previous": "ignored"}}):
            with self.assertRaises(ValueError):
                summarize(partial, 2)

    def test_content_failure_does_not_change_the_codex_handshake(self):
        cases = dict(h1_normal="ok", h1_reject="ok", h1_content="FAILED")
        report = run.report("a" * 40, "b" * 40, {"H1": cases})
        codex = report["clients"]["Codex"]
        self.assertEqual(codex["handshake"], "pass")
        self.assertEqual(codex["history_content"], "fail")
        self.assertEqual(codex["content_ownership"], "untested")
        self.assertEqual(report["packages"]["H1"]["status"], "fail")
        self.assertEqual(report["offline"], "fail")

    def test_duplicate_across_groups_cannot_replace_a_unique_case(self):
        from cross_version import summarize
        with self.assertRaises(ValueError):
            summarize({"H1": {"h1_content": "ok"}, "mock-codex": {"h1_content": "ok"}}, 2)
