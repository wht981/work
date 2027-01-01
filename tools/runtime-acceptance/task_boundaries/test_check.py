"""Counterexamples are overlays on actual production sources, never written to disk."""
import unittest

import check


class Boundaries(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.snapshot = check.snapshot()
        cls.proposal = cls.snapshot.index["coordination"]["root"] + "domain/proposal.rs"
        cls.review = cls.snapshot.index["compose"]["root"] + "delivery.rs"

    def modified(self, path, code):
        report = self.snapshot.audit({path: self.snapshot.sources[path] + "\n" + code})
        return report["errors"]

    def test_existing_guard_still_rejects_private_import(self):
        errors = self.modified(self.review, "use crate::{delivery::{eligibility::current_point}};")
        self.assertEqual(len(errors), 1)
        self.assertIn("eligibility", errors[0])
        self.assertIn(self.review, errors[0])

    def test_public_method_is_still_a_layer_violation(self):
        for path in [self.proposal, self.review]:
            with self.subTest(path=path):
                errors = self.modified(path, """
                    fn bypass() { core
                        .execution_submit_run(&who, now, &request, wire); }
                """)
                self.assertEqual(len(errors), 1)
                self.assertIn("execution_submit_run", errors[0])
                self.assertIn(path, errors[0])

    def test_extra_copy_with_renamed_binding_even_in_known_file(self):
        errors = self.modified(self.proposal, """
            fn second(fact: &InputRefFact) -> bool {
                fact.readable && /* visible */ !fact.revoked &&
                    !fact.version.trim().is_empty()
            }
        """)
        self.assertEqual(len(errors), 1)
        self.assertIn("input-version", errors[0])
        self.assertIn("second", errors[0])

    def test_task_submission_from_review(self):
        errors = self.modified(self.review, "fn bad() { core.execution_submit_task(args); }")
        self.assertEqual(len(errors), 1)
        self.assertIn("execution_submit_task", errors[0])

    def test_extraction_in_selection_is_not_a_fourth_copy(self):
        path = self.snapshot.index["coordination"]["root"] + "domain/selection.rs"
        code = """
            fn usable(v: &InputRefFact) -> bool {
                v.readable && !v.revoked && !v.version.trim().is_empty()
            }
            fn current_step_versions() { usable(&step); }
            fn selected_sources() { usable(&source); }
        """
        self.assertEqual(self.snapshot.audit({path: code})["errors"], [])
        duplicated = code.replace("usable(&source)",
                                  "source.readable && !source.revoked && !source.version.trim().is_empty()")
        errors = self.snapshot.audit({path: duplicated})["errors"]
        self.assertEqual(len(errors), 1)
        self.assertIn("selected_sources", errors[0])

    def test_duplicate_point_binding_in_composition(self):
        errors = self.modified(self.review, """
            fn copied() {
                if p.delivery_id != req.delivery_ids[n] || p.target_id != req.target_ids[n]
                    || p.version != req.versions[n] { return; }
            }
        """)
        self.assertEqual(len(errors), 1)
        self.assertIn("point-binding", errors[0])
        self.assertIn("current_point", errors[0])

    def test_one_rule_with_three_callers(self):
        # Source-only change drill. Each reader still obtains a fresh fact.
        shared = "f.readable && !f.revoked && !f.version.trim().is_empty()"
        readers = self.snapshot.known["input-version"]
        overlay = {p: "fn read() { usable(&f); }" for p in readers}
        overlay[self.proposal] += "\nfn usable(f: &InputRefFact) -> bool { " + shared + " }"
        report = self.snapshot.audit(overlay)
        self.assertEqual(report["errors"], [])
        self.assertEqual(len(report["decisions"]["input-version"]), 1)
        self.assertIn("#usable", report["decisions"]["input-version"][0])

    def test_reuse_and_non_code(self):
        self.assertEqual(self.modified(self.review, '''
            use crate::delivery::DeliveryApi;
            fn both() {
                api.record_decision(db, access, clock, a);
                api.record_decision(db, access, clock, b);
                // core.execution_submit_run();
                let msg = r#"f.readable && !f.revoked && !f.version.trim().is_empty()"#;
                if a.readable && !b.revoked && !a.version.trim().is_empty() {}
            }
            #[cfg(test)]
            mod tests { fn simulate() { core.execution_submit_run(); } }
        '''), [])
        self.assertEqual(self.snapshot.audit()["errors"], [])


if __name__ == "__main__":
    result = unittest.main(exit=False).result
    if not result.wasSuccessful() or result.skipped or not result.testsRun:
        raise SystemExit(1)
    print("C4 mutations rejected", result.testsRun)
