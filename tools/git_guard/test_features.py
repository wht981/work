"""Functional map. Executed by existing guard discovery, with no external services."""
import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch
from contextlib import redirect_stdout
from io import StringIO

from flow.features import command, hint, collisions
from flow.features.catalog import ROOT, VERSION, catalog, parse, validate, reference
from flow.features.impact import join


class FeatureMap(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cards = catalog()

    def test_every_reference_and_original_scenarios(self):
        audit = validate(self.cards)
        self.assertGreaterEqual(audit["scenarios"], 10)
        self.assertIn("chat.unknown", self.cards["CHAT-004"]["cases"])
        self.assertEqual("待定义", self.cards["CHAT-002"]["decision"])
        self.assertEqual([], self.cards["CHAT-002"]["tests"])
        self.assertNotIn("chat.CreateChat", audit["unmapped"])

    def test_bad_or_duplicate_declarations(self):
        raw = (ROOT / "design/features/chat.md").read_text()
        for broken in (raw + raw, raw.replace("CHAT-001", "BOT-001"),
                       raw.replace("- 禁止 ", "- 删除 ", 1), raw.replace("## CHAT-", "### CHAT-", 1)):
            with self.subTest(broken=broken[:50]), self.assertRaises(ValueError):
                parse("chat", broken)

    def test_dangling_links_and_missing_coverage(self):
        for field, bad in (("actions", ["chat.SaveBot"]), ("cases", ["chat.lost"]),
                           ("cases", ["T11"]), ("modules", ["ghost"]), ("issues", [987654]),
                           ("tests", ["../evil#test"]), ("tests", ["core/src/chat/tests.rs#missing"])):
            with self.subTest(field=field), self.assertRaises(ValueError):
                validate({**self.cards, "CHAT-001": {**self.cards["CHAT-001"], field: bad}})
        with self.assertRaises(ValueError):
            validate({key: dict(c, cases=[]) for key, c in self.cards.items()})

    def test_wrong_or_ambiguous_test(self):
        for source in ("fn real() {}", "#[test]\nfn real() {}\n#[test]\nfn real() {}"):
            with self.assertRaises(ValueError):
                reference("core/src/chat/tests.rs#real", lambda path: source)

    def test_zero_or_bounded_hint(self):
        self.assertEqual("", hint(["engineering/tasks/chore/186-feature-map.json", "design/features/"], [186]))
        self.assertEqual("", hint(["core/src/chatty/tests.rs"], []))
        self.assertIn("CHAT-004", hint(["core/src/chat/"], []))
        self.assertIn("CHAT-021", hint([], [154]))
        self.assertNotIn("SESSION-007", hint([], [26]))
        self.assertLessEqual(len(hint(["core/"], [])), 500)

    def run_json(self, *args):
        output = StringIO()
        with redirect_stdout(output):
            self.assertEqual(0, command([*args, "--json"]))
        return json.loads(output.getvalue())

    def test_query_from_user_or_module(self):
        with patch("subprocess.Popen", side_effect=AssertionError("unexpected process")), \
             patch.object(Path, "write_text", side_effect=AssertionError("unexpected write")):
            self.assertEqual(self.run_json("summary"), self.run_json("summary"))
            self.assertIn("CHAT-021", self.run_json("list", "--module", "harness")["items"])
            self.assertIn("CHAT-004", self.run_json("list", "--scope", "core/src/chat/mod.rs")["items"])
            self.assertIn("CHAT-004", self.run_json("list", "--issue", "155")["items"])
            self.assertNotIn("CHAT-002", self.run_json("list", "bot")["items"])

    def test_gaps_only_reads_local_blobs_in_installed_snapshot(self):
        original = subprocess.Popen

        def pinned(args, **kwargs):
            self.assertNotEqual("candidate", VERSION)
            self.assertEqual(["git", "cat-file", "blob"], args[:3])
            self.assertEqual(4, len(args))
            self.assertTrue(args[3].startswith(VERSION + ":"))
            self.assertEqual("1", kwargs["env"]["GIT_NO_LAZY_FETCH"])
            self.assertFalse(kwargs.get("shell"))
            return original(args, **kwargs)

        with patch("subprocess.Popen", side_effect=pinned), \
             patch.object(Path, "write_text", side_effect=AssertionError("unexpected write")):
            self.assertIn("CHAT-002", self.run_json("gaps")["items"])

    def test_common_scenarios_not_product_approval(self):
        rows = [dict(branch="feature/155-a", issue=155, scope=[]),
                dict(branch="feature/156-b", issue=156, scope=[]),
                dict(branch="chore/186-test", issue=186, scope=["design/features/"]),
                dict(branch="feature/158-bot", issue=158, scope=["core/src/coordination/"])]
        shared = collisions(self.cards, rows)
        self.assertEqual(["feature/155-a", "feature/156-b", "feature/158-bot"], shared["chat.unknown"])
        self.assertNotIn("chore/186-test", str(shared))
        focus = {"CHAT-004": self.cards["CHAT-004"]}
        self.assertEqual(shared["chat.unknown"], collisions(self.cards, rows, focus)["chat.unknown"])
        self.assertNotIn("T5", collisions(self.cards, rows, focus))

    def test_stale_or_missing_measurement_never_proves_readiness(self):
        name = "feature/155-demo"
        head, main = "a"*40, "b"*40
        row = dict(issue=155, head=head, integration="open", status="ready")
        snapshot = dict(main=main, observed="now", rows={name: row})
        data = dict(issue=155, clean=True, branch=name, head=head, policy=main, main=main,
                    tests={"records": dict(state="pass", head=head)}, relay=dict(state="clear"))
        with patch("flow.features.impact.VERSION", main):
            actual = join(self.cards, snapshot, {"feature/66-record": main}, data)
            self.assertEqual("pass", actual["current"]["tests"]["records"])
            self.assertNotIn(name, actual["mainRecords"])
            self.assertEqual("unknown", actual["human"])
            for change in (dict(clean=False), dict(head="c"*40), dict(main="c"*40),
                           dict(policy="c"*40), dict(tests={"records": dict(state="pass", head="c"*40)})):
                with self.subTest(change=change):
                    result = join(self.cards, snapshot, {}, {**data, **change})
                    self.assertEqual("stale", result["current"]["tests"]["records"])
            self.assertIsNone(join(self.cards, snapshot, {})["current"])
