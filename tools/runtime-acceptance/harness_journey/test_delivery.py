"""Exercise the delivery modes without compiling or touching a checkout."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import cross_version as cross
import run


class Delivery(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.suite = "a" * 40
        self.candidate = "b" * 40
        self.export = self.mock(run, "export")
        self.mock(cross, "append")
        self.overlay = self.mock(cross, "overlay")
        self.check = self.mock(cross, "check")
        self.check.side_effect = lambda root, package, names: dict.fromkeys(names, "ok")

    def mock(self, module, name):
        change = patch.object(module, name)
        self.addCleanup(change.stop)
        return change.start()

    def direct(self):
        return cross.replay(self.root, self.suite, candidate=self.candidate)

    def test_one_product_never_receives_pinned_sources(self):
        report = self.direct()
        self.overlay.assert_not_called()
        self.assertEqual([c.args[1] for c in self.export.call_args_list], [run.BASE, self.candidate])
        self.assertEqual(report["candidate"], self.candidate)
        self.assertNotIn("products", report)
        self.assertEqual(report["combined"]["tests"], 36)
        self.assertEqual(report["offline"], "pass")
        names = [n for c in self.check.call_args_list for n in c.args[2]]
        self.assertEqual(len(names), 37)
        self.assertEqual(len(set(names)), 37)
        self.assertTrue(set(cross.POLL).union({
            "h6_build_old_database", "h1_nested_owner", "h2_initialize_handoff",
            "h3_legacy_is_not_strict", "h7_output_closed", "catalog::h5_catalog_evidence",
        }).issubset(names))

    def test_incomplete_or_unbuilt_probe_cannot_pass(self):
        def incomplete(root, package, names):
            return {} if names == cross.POLL else dict.fromkeys(names, "ok")
        self.check.side_effect = incomplete
        with self.assertRaises(ValueError):
            self.direct()

    def test_direct_red_is_preserved(self):
        def red(root, package, names):
            return {n: "FAILED" if n == "h6_previous_database" else "ok" for n in names}
        self.check.side_effect = red
        report = self.direct()
        self.assertEqual(report["offline"], "fail")
        self.assertEqual(report["combined"]["failed"], 1)

    def test_negative_fixture_is_separate_from_the_repaired_default(self):
        default = cross.replay(self.root / "new", self.suite)
        old = cross.replay(self.root / "old", self.suite, historical=True)
        self.assertEqual(default["products"]["H6"], "371c4cc1c0a9eb018f1f155a6df1f0f8f9374ca1")
        self.assertEqual(old["products"]["H6"], "d5be294bfa028ba2263c13f540f31738e5d7773f")
        self.assertEqual(default["single"]["tests"], 7)
        self.assertEqual(default["combined"]["tests"], 36)
        self.assertEqual(self.overlay.call_count, 2)
        with self.assertRaises(ValueError):
            run.compare(default, run.encode(old))

    def test_failed_initialize_is_visible_for_opencode_only(self):
        def red(root, package, names):
            return {n: "FAILED" if n == "h2_initialize_handoff" else "ok" for n in names}
        self.check.side_effect = red
        report = self.direct()
        clients = report["clients"]
        self.assertEqual(clients["OpenCode"]["handshake"], "fail")
        for name in ("Codex", "Kimi Code"):
            self.assertEqual(clients[name]["handshake"], "pass")
        self.assertTrue(all(c["real"] == "untested" for c in clients.values()))

    def test_failed_seed_stops_before_product_measurements(self):
        self.check.side_effect = lambda *args: {"h6_build_old_database": "FAILED"}
        with self.assertRaises(ValueError):
            self.direct()
        self.assertEqual(self.export.call_count, 1)

    def test_only_nested_owner_fails_without_changing_handshakes(self):
        def red(root, package, names):
            return {n: "FAILED" if n == "h1_nested_owner" else "ok" for n in names}
        self.check.side_effect = red
        report = self.direct()
        combined = report["combined"]
        self.assertEqual((report["offline"], combined["offline"]), ("fail", "fail"))
        self.assertEqual((combined["tests"], combined["failed"]), (36, 1))
        rows = [name for group in combined["results"].values() for name in group]
        self.assertEqual(len(set(rows)), 36)
        self.assertEqual(combined["results"]["mock-codex"]["h1_nested_owner"], "FAILED")
        for client in report["clients"].values():
            self.assertEqual(client["handshake"], "pass")
        codex = report["clients"]["Codex"]
        self.assertEqual(codex["history_content"], "pass")
        self.assertEqual(codex["content_ownership"], "fail")
        self.assertEqual(codex["execution"], "pass")
