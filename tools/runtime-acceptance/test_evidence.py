"""A green process exit alone is never an acceptance result."""
import copy
import unittest

from evidence import BASE, CASES, CHAT_WRITER, CLIENTS, FAULTS, WRITER, evaluate, record, versions

VERSION = versions("1" * 40, "2" * 40)


def sample():
    return [record(case, expected.copy(), VERSION, WRITER.copy(), CHAT_WRITER.copy())
            for case, expected in CASES.items()]


class Reject(unittest.TestCase):
    def rejected(self, rows, case, reason):
        report = evaluate(rows, VERSION)
        self.assertEqual(report["offline"], "fail")
        for name, result in report["paths"].items():
            if name == case:
                self.assertEqual(result["verdict"], "fail")
                self.assertIn(reason, result["errors"])
            else:
                self.assertEqual(result["verdict"], "pass", name)

    def test_each_path_has_its_own_failing_control(self):
        self.assertEqual(set(FAULTS), {f"T{i}" for i in range(11)})
        for row in sample():
            case = row["case"]
            with self.subTest(case=case):
                changed = sample()
                changed[int(case[1:])]["observed"] = row["control"]
                self.rejected(changed, case, FAULTS[case][0])

    def test_resend_after_first_frame_timeout(self):
        rows = sample()
        rows[4]["observed"]["wire.resends"] = 1
        self.rejected(rows, "T4", "wire.resends")

    def test_crossed_approval_even_with_same_server_request(self):
        rows = sample()
        rows[2]["observed"]["wire.answer_thread"] = "B"
        self.rejected(rows, "T2", "wire.answer_thread")

    def test_zero_tests_missing_duplicate_or_empty_suite(self):
        rows = sample()
        rows[1]["tests"] = 0
        self.rejected(rows, "T1", "tests")
        self.rejected(sample()[:-1], "T10", "missing")
        self.rejected(sample() + sample()[0:1], "T0", "duplicate")
        self.assertEqual(evaluate([], VERSION)["offline"], "fail")

    def test_version_drift_and_wrong_candidate_are_local(self):
        for key, wrong in (("base", "1" * 40), ("candidate", BASE), ("head", "2" * 40),
                           ("interface", "next"), ("mode", "account")):
            rows = sample()
            rows[7][key] = wrong
            self.rejected(rows, "T7", key)

    def test_control_must_fail_for_the_intended_reason(self):
        rows = sample()
        rows[9]["control"] = rows[9]["observed"].copy()
        self.rejected(rows, "T9", "control")
        rows[9]["control"].clear()
        self.rejected(rows, "T9", "control")

    def test_fewer_clients_never_means_full_pass(self):
        for client in CLIENTS:
            rows = sample()
            rows[5]["clients"].remove(client)
            result = evaluate(rows, VERSION)
            self.assertEqual(result["offline"], "untested")
            self.assertEqual(result["paths"]["T5"]["verdict"], "untested")
            self.assertEqual(result["paths"]["T1"]["verdict"], "pass")

    def test_no_false_counts_or_unreported_fields(self):
        for bad in (True, 1.0, -1, "1", None):
            rows = sample()
            rows[1]["observed"]["ledger.runs"] = bad
            self.rejected(rows, "T1", "ledger.runs")
        rows = sample()
        rows[4]["observed"]["unexpected"] = "untrusted secret"
        self.rejected(rows, "T4", "unknown observation")
        self.assertNotIn("untrusted secret", str(evaluate(rows, VERSION)))

    def test_offline_is_separate_from_candidate_and_human_acceptance(self):
        rows = sample()
        before = copy.deepcopy(rows)
        result = evaluate(rows, VERSION)
        self.assertEqual(rows, before)
        self.assertEqual(result["offline"], "pass")
        self.assertTrue(all(value == "untested" for value in result["unverified"].values()))
        partial = evaluate([rows[2]], VERSION, ["T2"])
        self.assertEqual(partial["offline"], "partial")
        self.assertEqual(partial["paths"]["T1"]["verdict"], "not_applicable")
