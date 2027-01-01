"""No installed client, account, Internet or sibling checkout required."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import client_wave as wave
from flow.features import parser, query
from flow.features.dispatch import ticket
import issues
from lifecycle import schema, record
from thread_titles import PLAN, catalog

BASE = "a" * 40


def task(n, base=BASE):
    line = wave.LINES[n]
    data = dict(branch=line.branch, base=base, depends=[base], scope=list(line.scope), issue=n,
                owner=f"wave-{n}", goal="slice", acceptance="tests", status="ready",
                evidence="isolated", risks="integration", next="review")
    if line.branch.startswith("feature/"):
        data["feature_plan"] = ticket(base, line.feature, n, line.scope)
    return data


def remote(n):
    line = wave.LINES[n]
    kind, marker = ("test", "Scenario") if line.branch.startswith("test/") else ("delivery", "Feature")
    return dict(number=n, state="open", body=f"Work-{marker}: {line.feature}\n",
                issue_dependencies_summary={"blocked_by": 0},
                labels=[{"name": f"type:{kind}"}, {"name": "status:ready"}])


class WaveTest(unittest.TestCase):
    def test_registry(self):
        names = set()
        titles = catalog(PLAN.read_text())
        self.assertEqual(len(wave.LINES), 18)
        for n, entry in wave.LINES.items():
            self.assertIn(n, titles)
            self.assertNotIn(entry.name, names)
            self.assertTrue(set(entry.join) <= names)
            names.add(entry.name)
            self.assertEqual(entry.branch.startswith("test/"),
                             entry.name in ("A8", "B6", "C1", "C2", "C3", "C4"))
            self.assertTrue(any(p.endswith("/tests/" + entry.target + ".rs") for p in entry.scope))
            schema(task(n), entry.branch)
            with self.assertRaises(SystemExit):
                schema(dict(task(n), scope=["core/"]), entry.branch)

    def test_plan(self):
        args = parser().parse_args(["plan", "--dispatch"] +
                                   [a for raw in wave.proposals() for a in ("--line", raw)])
        with patch("lifecycle.active", return_value=[]), patch("flow.launch.unreserved"), \
                patch("flow.features.dispatch.baseline", return_value=BASE), \
                patch("flow.features.dispatch.open_prs", return_value={}), \
                patch("flow.features.dispatch.related", return_value=[]), \
                patch("issues.live", side_effect=remote) as live, patch("client_wave.baseline") as gate:
            gate.side_effect = SystemExit("未合入")
            with self.assertRaisesRegex(ValueError, "未合入"):
                query(args)
            live.assert_not_called()
            gate.side_effect = None
            plan = query(args)["plan"]
            self.assertEqual(len(plan["clearOfOverlap"]), 18)
            self.assertEqual(plan["conflicts"], [])
            self.assertEqual(set(plan["tickets"].values()),
                             {task(n)["feature_plan"] for n in wave.LINES if "feature_plan" in task(n)})
            self.assertEqual(len(plan["tickets"]), 12)

    def test_bound_even_for_tests(self):
        with patch("issues.live", side_effect=remote), patch("issues.transition") as change, \
                patch("client_wave.baseline"), patch("flow.launch.load", return_value={}), \
                patch("flow.features.dispatch.require_free"), patch("flow.features.dispatch.baseline", return_value=BASE):
            for n in (316, 323):
                with self.assertRaisesRegex(SystemExit, "绑定"):
                    issues.claim(n, task(n))
                with patch("flow.launch.load", return_value={str(n): {}}), patch("flow.launch.check") as check:
                    issues.claim(n, task(n))
                    check.assert_called_once_with(n, task(n))
            self.assertEqual(change.call_count, 2)

    def test_stale_claim(self):
        with patch("issues.live", side_effect=remote), patch("issues.transition") as change, \
                patch("client_wave.baseline"), patch("client_wave.require_bound"), \
                patch("flow.features.dispatch.require_free") as free, \
                patch("flow.features.dispatch.baseline", return_value="b" * 40):
            for n in (316, 323):
                with self.assertRaisesRegex(SystemExit, "主线"):
                    issues.claim(n, task(n))
                free.assert_called_with({n})
            change.assert_not_called()

    def test_previous_batch(self):
        with patch("lifecycle.load_record", return_value={"status": "ready"}) as read:
            wave.baseline(BASE)
            self.assertEqual(read.call_count, 4)
            read.return_value = {"status": "active"}
            with self.assertRaisesRegex(SystemExit, "缺少批次"):
                wave.baseline(BASE)

    def test_role(self):
        for n in (316, 323):
            item = remote(n)
            key = task(n).get("feature_plan", "").partition(":")[0]
            issues.feature_link(item, key)
            for bad in [dict(item, body=item["body"] * 2), dict(item, labels=[])]:
                with self.assertRaises(SystemExit):
                    issues.feature_link(bad, key)
        with self.assertRaises(SystemExit):
            schema(dict(task(323), feature_plan="SESSION-006:fake"), task(323)["branch"])

    def test_batch(self):
        with tempfile.TemporaryDirectory() as d, patch("client_wave.baseline"):
            root = Path(d)
            self.assertEqual(wave.selected(root), [])
            with self.assertRaises(SystemExit):
                wave.selected(root, complete=True)
            for n, line in wave.LINES.items():
                path = root / record(line.branch)
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(json.dumps(task(n)))
            self.assertEqual(len(wave.selected(root, complete=True)), 18)
            path.write_text(json.dumps(task(n, "b" * 40)))
            with self.assertRaisesRegex(SystemExit, "基线"):
                wave.selected(root, complete=True)

    def test_receipts(self):
        row = wave.LINES[316]
        good = ("test mod1::wave_a1_normal ... ok\ntest wave_a1_reject ... ok\n"
                "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s")
        self.assertEqual(wave.verify(row, good), 2)
        for bad in ["", good + "\n" + good, good.replace("2 passed", "3 passed"),
                    good.replace("0 ignored", "1 ignored"), good.replace("0 filtered", "1 filtered"),
                    good.replace("normal", "reject"), good.replace("a1_reject", "b1_reject"),
                    good + "\ntest extra ... ignored", good.replace(" ... ok", " ... FAILED")]:
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                wave.verify(row, bad)
