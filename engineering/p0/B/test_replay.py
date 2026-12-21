from contextlib import closing
import tempfile
import unittest
from pathlib import Path

from replay import current_version, database, evidence, import_batch, pending, status, unknown
from scenario import ACCEPT, CORRECT, LATE, OPEN, REVOKE, event


class RecordsTest(unittest.TestCase):
    def setUp(self):
        self.db = database()
        self.addCleanup(self.db.close)
        self.receipts = import_batch(self.db, OPEN)

    def test_external_c_can_be_the_first_version_without_a_run(self):
        project = event("clean", "project", project="clean", name="前端")
        version = event("importC", "version", project="clean", artifact="composer",
                        revision="C", source="import", run=None, previous=None)
        receipts = import_batch(self.db, [project, version])
        self.assertEqual(import_batch(self.db, [dict(reversed(list(version.items())))]),
                         receipts[1:])
        self.assertEqual(current_version(self.db, "clean", "composer"), "importC")
        self.assertIsNone(status(self.db, "importC")["run"])
        self.assertEqual(unknown(self.db, "clean"), [])

    def test_shared_question_preserves_both_reports(self):
        questions = pending(self.db, "work")
        self.assertEqual([q["id"] for q in questions], ["enter"])
        reports = evidence(self.db, "enter")
        self.assertEqual([(r["source"], r["finding"]) for r in reports],
                         [("keyboard", "回车发送"), ("editor", "回车换行")])
        self.assertEqual(len({r["basis"] for r in reports}), 2)
        self.assertEqual(status(self.db, "vA")["judgments"][0]["verdict"], "退回")
        self.assertIsNone(status(self.db, "vC")["run"])

    def test_accepted_c_never_inherits_b_test(self):
        import_batch(self.db, [ACCEPT])
        self.assertFalse(pending(self.db, "work"))
        before = status(self.db, "vC")
        self.assertEqual(before["judgments"][0]["verdict"], "接受")
        self.assertEqual(before["tests"], [])
        import_batch(self.db, [LATE])
        self.assertEqual(status(self.db, "vC"), before)
        self.assertTrue(before["current"])
        b = status(self.db, "vB")
        self.assertFalse(b["current"])
        self.assertEqual([(t["basis"], t["finding"]) for t in b["tests"]],
                         [("输入法组合期间不误发", "通过")])
        self.assertEqual([r["id"] for r in unknown(self.db, "work")], [b["run"]])

    def test_late_opinion_is_visible_but_not_retroactive(self):
        late = dict(OPEN[-1], id="later", source="third")
        import_batch(self.db, [ACCEPT, late])
        self.assertEqual(len(evidence(self.db, "enter")), 3)
        self.assertEqual(len(evidence(self.db, "enter", "accept")), 2)
        self.assertFalse(pending(self.db, "work"))
        import_batch(self.db, [REVOKE])
        self.assertTrue(evidence(self.db, "enter", "accept")[1]["withdrawn"])

    def test_repeat_and_conflict_rollback(self):
        self.assertEqual(import_batch(self.db, OPEN), self.receipts)
        with self.assertRaises(ValueError):
            import_batch(self.db, [ACCEPT, dict(OPEN[-1], basis="内容变了")])
        self.assertEqual(len(pending(self.db, "work")), 1)
        self.assertEqual(len(evidence(self.db, "enter")), 2)

    def test_same_display_name_and_wrong_targets(self):
        self.assertEqual(current_version(self.db, "work", "composer"), "vC")
        self.assertEqual(current_version(self.db, "other", "composer"), "otherC")
        self.assertEqual(pending(self.db, "other"), [])
        self.assertEqual(unknown(self.db, "other"), [])
        self.assertEqual(status(self.db, "otherC")["tests"], [])
        for event in [dict(ACCEPT, version="otherC"), dict(LATE, version="vC"),
                      dict(OPEN[-1], id="foreign", version="otherC"),
                      dict(ACCEPT, question="old", version="vA", prior="reject")]:
            with self.subTest(event=event), self.assertRaises(ValueError):
                import_batch(self.db, [event])

    def test_correction_preserves_history_and_rejects_stale_write(self):
        import_batch(self.db, [ACCEPT, CORRECT, LATE])
        with self.assertRaises(ValueError):
            import_batch(self.db, [dict(CORRECT, id="stale")])
        self.assertEqual(status(self.db, "vC")["judgments"][0]["id"], CORRECT["id"])
        history = self.db.execute(
            "SELECT id, prior, effective FROM judgments WHERE question='enter' ORDER BY seq"
        )
        self.assertEqual([tuple(row) for row in history],
                         [("accept", None, 0), ("correct", "accept", 1)])
        self.assertEqual([q["id"] for q in pending(self.db, "work")], ["enter"])

    def test_withdrawal_redacts_and_stops_new_evidence_in_scope(self):
        import_batch(self.db, [ACCEPT, REVOKE])
        self.assertEqual(import_batch(self.db, OPEN), self.receipts)
        first, second = evidence(self.db, "enter")
        self.assertEqual(first["finding"], "回车发送")
        self.assertIsNone(second["basis"])
        self.assertIsNone(second["finding"])
        self.assertNotIn(OPEN[-1]["basis"], "\n".join(self.db.iterdump()))
        self.assertEqual(status(self.db, "vC")["judgments"][0]["id"], ACCEPT["id"])
        with self.assertRaises(ValueError):
            import_batch(self.db, [dict(OPEN[-1], id="more")])
        import_batch(self.db, [dict(LATE, project="other", version="otherC", run=None, source="editor")])
        self.assertEqual(len(status(self.db, "otherC")["tests"]), 1)

    def test_only_reconciliation_clears_unknown(self):
        retry = event("retry", "run", delegation="investigate",
                      external="sim/session-3/run-2", at="09:10")
        import_batch(self.db, [retry, LATE])
        self.assertEqual([r["id"] for r in unknown(self.db, "work")], ["runB"])
        check = event("check", "reconciled", run="runB", at="09:20", reason="已核实中止")
        with self.assertRaises(ValueError):
            import_batch(self.db, [dict(check, run="retry")])
        import_batch(self.db, [check])
        self.assertEqual(unknown(self.db, "work"), [])
        self.assertEqual(len(status(self.db, "vB")["tests"]), 1)

    def test_old_version_cannot_become_current_on_late_delivery(self):
        with self.assertRaises(ValueError):
            import_batch(self.db, [event("late", "version", artifact="composer",
                                        revision="B2", previous="vA", run="runB", source="sandbox")])
        self.assertTrue(status(self.db, "vC")["current"])
        with self.assertRaises(ValueError):
            import_batch(self.db, [dict(OPEN[-1], id="wrong", version="vB")])

    def test_withdrawn_test_is_no_longer_a_pass(self):
        import_batch(self.db, [ACCEPT, LATE])
        with self.assertRaises(ValueError):
            import_batch(self.db, [dict(REVOKE, source="runner"), dict(LATE, id="new")])
        self.assertEqual(status(self.db, "vB")["tests"][0]["finding"], "通过")
        import_batch(self.db, [dict(REVOKE, source="runner"), LATE])
        test = status(self.db, "vB")["tests"][0]
        self.assertTrue(test["withdrawn"])
        self.assertIsNone(test["finding"])
        self.assertEqual(status(self.db, "vC")["tests"], [])

    def test_reopen_and_replay(self):
        events = OPEN + [ACCEPT, LATE, CORRECT, REVOKE]
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as folder:
            path = Path(folder) / "records.sqlite"
            with closing(database(path)) as db:
                receipts = import_batch(db, events)
            with closing(database(path)) as db:
                self.assertEqual(import_batch(db, events), receipts)
                self.assertEqual(len(unknown(db, "work")), 1)
                self.assertIsNone(evidence(db, "enter")[1]["finding"])
                self.assertEqual(len(status(db, "vB")["tests"]), 1)
                self.assertEqual(db.execute("PRAGMA integrity_check").fetchone()[0], "ok")
                self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])


if __name__ == "__main__":
    unittest.main()
