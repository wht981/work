"""Exercise the offline #150 matrix with no account or external service."""
from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import conversation as batch
import issues
from flow.features import parser, query
from flow.features.catalog import ROOT
from flow.features.dispatch import ticket
from lifecycle import schema
from thread_titles import PLAN, catalog


BASE = "a" * 40


def issue(n):
    key = batch.LINES[n].feature
    kind, marker = ("test", "Scenario") if n == 218 else ("delivery", "Feature")
    return dict(number=n, state="open", body=f"Work-{marker}: {key}\n",
                issue_dependencies_summary={"blocked_by": 0},
                labels=[{"name": f"type:{kind}"}, {"name": "status:ready"}])


def task(n):
    v = batch.LINES[n]
    t = dict(issue=n, branch=v.branch, scope=list(v.scope), depends=[BASE], base=BASE,
             status="ready", owner=v.name, goal=v.feature, acceptance="offline",
             next="review", evidence="counts", risks="unverified integration")
    if n != 218:
        t["feature_plan"] = ticket(BASE, v.feature, n, v.scope)
    return t


def results(lines):
    return "\n".join(f"test unit::nested::{name} ... ok" for name in sorted(batch.expected(lines)))


class ConversationPlan(unittest.TestCase):
    def test_disjoint_matrix_matches_stages_and_plan(self):
        stages = catalog(PLAN.read_text())
        plan = (ROOT / "engineering/CONVERSATION-PLAN.md").read_text()
        self.assertEqual(list(batch.LINES), list(range(212, 219)))
        prior = set()
        for n, v in batch.LINES.items():
            self.assertEqual(stages[n][0], "P2-B" + chr(ord("P") + n - 212))
            self.assertEqual(v.name, f"V{n - 211}")
            self.assertTrue(set(v.join) <= prior)
            self.assertEqual(n == 218, v.branch.startswith("test/"))
            self.assertTrue(all(path.startswith("core/tests/" if n == 218 else "core/")
                                for path in v.scope))
            row, = [r for r in plan.splitlines() if r.startswith(f"| {v.name} [#{n}]")]
            self.assertIn(f"| {v.feature} |", row)
            join = "、".join(v.join) or "无"
            cases = "、".join(f"J{i:02d}" for i in v.cases)
            self.assertIn(f"| {join} | {cases} |", row)
            if n == 218:
                self.assertEqual(prior, set(v.join))
                self.assertEqual(v.cases, tuple(range(1, 11)))
            prior.add(v.name)
        self.assertEqual(len(batch.expected(batch.LINES.values())), 58)

    def test_dispatch_checks_all_seven_and_grants_only_six_tickets(self):
        args = parser().parse_args(["plan", "--conversation", "--dispatch"])
        with patch("lifecycle.active", return_value=[]), \
                patch("flow.features.dispatch.baseline", return_value=BASE), \
                patch("flow.features.dispatch.open_prs", return_value={}), \
                patch("flow.features.dispatch.related", return_value=[]), \
                patch("issues.live", side_effect=issue) as live:
            data = query(args)["plan"]
            self.assertEqual(live.call_count, 7)
            self.assertFalse(data["conflicts"])
            self.assertEqual(len(data["lines"]), 7)
            self.assertEqual(set(data["tickets"].values()),
                             {task(n)["feature_plan"] for n in range(212, 218)})
            for drift in (dict(issue(218), labels=issue(212)["labels"]),
                          dict(issue(218), body="Work-Scenario: CHAT-021")):
                live.side_effect = lambda n: drift if n == 218 else issue(n)
                with self.assertRaises(ValueError):
                    query(args)
            args.line = batch.proposals()
            with self.assertRaises(ValueError):
                query(args)

    def test_spoofed_role_marker_or_assignment(self):
        v = batch.LINES[218]
        with self.assertRaises(ValueError):
            batch.dispatch_key(218, issue(217), v.feature, set(v.scope))
        for key, scope in [(v.feature, {"core/"}), ("CHAT-010", set(v.scope))]:
            with self.assertRaises(ValueError):
                batch.dispatch_key(218, issue(218), key, scope)
        for n in batch.LINES:
            t = task(n)
            schema(t, t["branch"], True)
            for change in (dict(scope=["ui/"]), dict(branch=f"chore/{n}-wrong"),
                           dict(depends=[]), dict(feature_plan="CHAT-999:x")):
                bad = dict(t, **change)
                with self.assertRaises(SystemExit):
                    schema(bad, bad["branch"], True)

    def test_live_role_at_dispatch_claim_and_final_pr(self):
        for n in batch.LINES:
            t, item = task(n), issue(n)
            key = t.get("feature_plan", "").partition(":")[0]
            wrong = issue(212 if n == 218 else 218)
            pr = dict(head=dict(ref=t["branch"], sha=BASE), base=dict(ref="main"),
                      draft=False, title="delivery", body=f"Closes #{n}\nWork-Relay: #{n} {BASE} clear")
            with patch("issues.live", return_value=item), patch("issues.transition") as change, \
                    patch("flow.features.dispatch.require_free"), \
                    patch("flow.features.dispatch.baseline", return_value=BASE):
                issues.claim(n, t)
                change.assert_called_once_with(item, "in-progress")
                with patch("issues.status", return_value="in-review"):
                    self.assertTrue(issues.verify_pr(pr, t))
            for drift in (dict(item, labels=wrong["labels"]),
                          dict(item, labels=item["labels"] + wrong["labels"][:1]),
                          dict(item, body=item["body"].replace(batch.LINES[n].feature, "CHAT-999")),
                          dict(item, body=item["body"] + "Work-Scenario: CHAT-021"),
                          dict(item, body=wrong["body"])):
                with patch("issues.live", return_value=drift), patch("issues.transition") as change:
                    with self.assertRaises(SystemExit):
                        issues.feature_link(drift, key)
                    with self.assertRaises(SystemExit):
                        issues.claim(n, t)
                    change.assert_not_called()
                    with patch("issues.status", return_value="in-review"), self.assertRaises(SystemExit):
                        issues.verify_pr(pr, t)

    def test_delivered_subset_does_not_certify_whole_batch(self):
        with tempfile.TemporaryDirectory() as d, redirect_stdout(StringIO()):
            root = Path(d)
            self.assertFalse(batch.selected(root))
            for n, v in batch.LINES.items():
                with self.assertRaises(SystemExit):
                    batch.selected(root, complete=True)
                with self.assertRaises(SystemExit):
                    batch.selected(root, line=v.name)
                path = root / f"engineering/tasks/{v.branch}.json"
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(json.dumps(task(n)))
                self.assertEqual(batch.selected(root, line=v.name), [v])
            self.assertEqual(len(batch.selected(root, complete=True)), 7)
            path.write_text(json.dumps(dict(task(218), status="active")))
            with self.assertRaises(SystemExit):
                batch.selected(root, complete=True)

    def test_each_named_case_must_run_once(self):
        lines = list(batch.LINES.values())
        output = results(lines)
        self.assertEqual(batch.verify(lines, output), 58)
        for invalid in ("", "test result: ok. 0 passed", output.split("\n", 1)[1],
                        output + "\n" + output, output.replace("ok", "ignored", 1),
                        output.replace("ok", "FAILED", 1)):
            with self.assertRaises(SystemExit):
                batch.verify(lines, invalid)

    def test_nonzero_process_fails_despite_matching_lines(self):
        lines = [batch.LINES[212]]
        with patch("conversation.selected", return_value=lines), redirect_stdout(StringIO()), \
                patch("conversation.subprocess.run", return_value=subprocess.CompletedProcess(
                    [], 1, stdout=results(lines))) as cargo:
            with self.assertRaises(subprocess.CalledProcessError):
                batch.run(line="V1")
            self.assertIn("--offline", cargo.call_args.args[0])
            self.assertIn("v1_j", cargo.call_args.args[0])
