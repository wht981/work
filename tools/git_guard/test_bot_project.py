"""Exercise the new batch with isolated task data and synthetic cargo output."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import bot_project as bp
from flow.features import parser, query
from flow.features.catalog import ROOT
from flow.features.dispatch import ticket
import issues
from lifecycle import schema, dependencies
from thread_titles import PLAN, catalog


BASE = "40a0615b7f4c3780ae653ef55d69fc7c49b29c6e"


def task(n, sha=BASE):
    line = bp.LINES[n]
    result = dict(branch=line.branch, base=sha, depends=[sha], scope=list(line.scope), issue=n,
                  owner=f"bp-{n}", goal="slice", acceptance="tests", status="ready",
                  evidence="isolated", risks="integration", next="review")
    if line.branch.startswith("feature/"):
        result["feature_plan"] = ticket(sha, line.feature, n, line.scope)
    return result


def remote(n):
    line = bp.LINES[n]
    kind, marker = ("test", "Scenario") if n in (252, 260) else ("delivery", "Feature")
    return dict(number=n, state="open", body=f"Work-{marker}: {line.feature}\n",
                issue_dependencies_summary={"blocked_by": 0},
                labels=[{"name": f"type:{kind}"}, {"name": "status:ready"}])


class TestBotProject(unittest.TestCase):
    def test_rework_reserves_only_exact_legacy_claims_without_permitting_delivery(self):
        from lifecycle import active, no_overlap, record
        base = "40a0615b7f4c3780ae653ef55d69fc7c49b29c6e"
        for n, extra in ((246, ["core/src/coordination/port.rs", "core/src/coordination/tests.rs"]),
                         (259, ["core/src/compose/mod.rs"])):
            line = bp.LINES[n]
            with self.subTest(n=n), tempfile.TemporaryDirectory() as directory:
                new = dict(task(n, base), owner=f"bp-{n}")
                scope = [s for s in line.scope if s not in extra]
                old = dict(new, scope=scope, feature_plan=ticket(base, line.feature, n, scope))
                root = Path(directory)
                path = root / record(line.branch)
                path.parent.mkdir(parents=True)
                path.write_text(json.dumps(old))
                listing = f"worktree {root}\0branch refs/heads/{line.branch}\0\0".encode()
                with patch("lifecycle.git", return_value=listing), patch("lifecycle.exists", return_value=False):
                    self.assertEqual(list(active(inventory=True)), [old])
                    self.assertEqual(list(active()), [new])
                for p in extra:
                    self.assertIn(p, new["scope"])
                    with self.assertRaisesRegex(SystemExit, "范围冲突"):
                        no_overlap(dict(branch="fix/999-other", scope=[p]), [old])
                for changes in (dict(base="c" * 40), dict(branch="fix/999-other"), dict(owner="other"),
                                dict(issue=250), dict(depends=["c" * 40]), dict(feature_plan=new["feature_plan"]),
                                dict(scope=scope[:-1])):
                    other = dict(old, **changes)
                    self.assertIs(bp.rework_scope(other), other)
                for invalid in (old, dict(new, feature_plan=old["feature_plan"]),
                                dict(new, owner="other"), task(n, "c" * 40),
                                dict(new, feature_plan=line.feature + ":invalid")):
                    with self.assertRaises(SystemExit):
                        schema(invalid, line.branch)
                    path.write_text(json.dumps(invalid))
                    with self.assertRaises(SystemExit):
                        bp.selected(root, line=line.name)
                self.assertEqual(bp.rework_scope(old), new)
                self.assertIs(bp.rework_scope(new), new)
                path.write_text(json.dumps(new))
                with patch("bot_project.baseline"):
                    self.assertEqual(bp.selected(root, line=line.name), [line])

    def test_followup_titles(self):
        table = catalog(PLAN.read_text())
        for n, code in zip([*range(273, 281), 288, 289], ["CZ", "DA", "DB", "DC", "DD", "DE", "DF", "DG", "DH", "DI"]):
            self.assertEqual(table[n][0], "P2-" + code)

    def test_plan_matches_stages_and_has_no_dependency_cycle(self):
        table = catalog(PLAN.read_text())
        plan = (ROOT / "engineering/BOT-PROJECT-PLAN.md").read_text()
        self.assertEqual(table[261][0], "P2-CX")
        self.assertEqual(list(bp.LINES), list(range(245, 261)))
        pending = {line.name: set(line.join) for line in bp.LINES.values()}
        self.assertEqual(len(pending), 16)
        while pending:
            done = {name for name, inputs in pending.items() if not inputs}
            self.assertTrue(done)
            pending = {name: inputs - done for name, inputs in pending.items() if name not in done}
        for n, line in bp.LINES.items():
            self.assertEqual(table[n][0], "P2-C" + chr(ord("H") + n - 245))
            row, = [s for s in plan.splitlines() if s.startswith(f"| {line.name} [#{n}]")]
            self.assertIn(f"| {line.feature} | {'、'.join(line.join) or '无'} |", row)
            self.assertTrue(all(p.startswith(("core/src/", "core/tests/")) for p in line.scope))
            if n in (252, 260):
                self.assertTrue(all(p.startswith("core/tests/") for p in line.scope))
                self.assertEqual(set(line.join), {line.name[0] + str(i) for i in range(1, 8)})
            else:
                self.assertTrue(any(p.startswith("core/src/") for p in line.scope))

    def test_dispatch_and_missing_baseline(self):
        args = parser().parse_args(["plan", "--bot-project", "--dispatch"])
        with patch("lifecycle.active", return_value=[]), patch("flow.launch.unreserved"), \
                patch("flow.features.dispatch.baseline", return_value=BASE), \
                patch("flow.features.dispatch.open_prs", return_value={}), \
                patch("flow.features.dispatch.related", return_value=[]), \
                patch("issues.live", side_effect=remote) as live, patch("bot_project.baseline") as gate:
            gate.side_effect = SystemExit("未合入")
            with self.assertRaisesRegex(ValueError, "未合入"):
                query(args)
            live.assert_not_called()
            gate.side_effect = None
            plan = query(args)["plan"]
            self.assertEqual(live.call_count, 16)
            self.assertEqual(len(plan["lines"]), 16)
            self.assertFalse(plan["conflicts"])
            self.assertEqual(set(plan["tickets"].values()),
                             {task(n)["feature_plan"] for n in bp.LINES if n not in (252, 260)})
        for other in (["--conversation"], ["--continuity"], ["--line", bp.proposals()[0]]):
            with self.assertRaises(ValueError):
                query(parser().parse_args(["plan", "--bot-project", *other]))

    def test_bind_role_scope_and_claim(self):
        for n, line in bp.LINES.items():
            data = task(n)
            schema(data, line.branch)
            bad = remote(n)
            bad["labels"] = remote(245 if n in (252, 260) else 252)["labels"]
            key = "" if n in (252, 260) else line.feature
            issues.feature_link(remote(n), key)
            for changed in (bad, dict(remote(n), body=remote(n)["body"] + "Work-Scenario: BOT-002")):
                with self.assertRaises(SystemExit):
                    issues.feature_link(changed, key)
            for change in (dict(scope=["core/"]), dict(branch=line.branch + "-duplicate"),
                           dict(depends=["d" * 40]), dict(feature_plan="CHAT-001:bad")):
                other = dict(data, **change)
                with self.assertRaises(SystemExit):
                    schema(other, other["branch"])
            with patch("lifecycle.value", return_value="d" * 40):
                with self.assertRaisesRegex(SystemExit, "最新 main"):
                    dependencies(data, "main", "HEAD", starting=True)
            with patch("issues.live", return_value=remote(n)), patch("bot_project.baseline"), \
                    patch("flow.launch.load", return_value={}), patch("issues.transition") as transition:
                with self.assertRaisesRegex(SystemExit, "独占派工"):
                    issues.claim(n, data)
                transition.assert_not_called()

    def test_workers_must_match_and_cannot_claim_twice(self):
        for n in (245, 252, 260):
            data = task(n)
            row = dict(state="bound", worker="worker", branch=data["branch"], base=BASE)
            with patch("issues.live", return_value=remote(n)), patch("bot_project.baseline"), \
                    patch("flow.features.dispatch.baseline", return_value=BASE), \
                    patch("flow.features.dispatch.require_free"), patch("flow.launch.actor", return_value="worker"), \
                    patch("flow.launch.available_worker"), patch("relay.identity", return_value="worker"), \
                    patch("flow.launch.load", return_value={str(n): row}), patch("issues.transition") as change:
                issues.claim(n, data)
                change.assert_called_once()
                row["worker"] = "other"
                with self.assertRaises(SystemExit):
                    issues.claim(n, data)
                row["worker"] = "worker"
                with patch("issues.status", return_value="in-progress"), self.assertRaises(SystemExit):
                    issues.claim(n, data)
                change.assert_called_once()

    def test_baseline_checks_each_parent(self):
        previous = dict(status="ready", base=BASE)
        with patch("lifecycle.load_record", return_value=previous) as load:
            bp.baseline.__wrapped__(BASE)
            self.assertEqual(load.call_count, 10)
            load.return_value = dict(previous, status="active")
            with self.assertRaises(SystemExit):
                bp.baseline.__wrapped__(BASE)
            load.side_effect = [previous] * 9 + [dict(previous, base="b" * 40)]
            with self.assertRaises(SystemExit):
                bp.baseline.__wrapped__(BASE)

    def test_partial_ready_and_mixed_base(self):
        with tempfile.TemporaryDirectory() as root, patch("bot_project.baseline"):
            root = Path(root)
            self.assertEqual([], bp.selected(root))
            for n in bp.LINES:
                file = root / f"engineering/tasks/{bp.LINES[n].branch}.json"
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text(json.dumps(task(n)))
                if n == 245:
                    self.assertEqual(1, len(bp.selected(root, line="B1")))
                    with self.assertRaises(SystemExit):
                        bp.selected(root, complete=True)
            self.assertEqual(16, len(bp.selected(root, complete=True)))
            for bad in (dict(task(260), status="active"), task(260, "d" * 40)):
                file.write_text(json.dumps(bad))
                with self.assertRaises(SystemExit):
                    bp.selected(root, complete=True)

    def test_exactly_sixty_nonignored_assertions(self):
        lines = list(bp.LINES.values())
        names = bp.expected(lines)
        rows = [f"test module::{name} ... ok" for name in sorted(names)]
        output = "\n".join(rows)
        self.assertEqual(60, bp.verify(lines, output))
        for bad in ("", "\n".join(rows[:-1]), output + "\n" + rows[0],
                    output.replace(" ... ok", " ... ignored", 1), output.replace(" ... ok", " ... FAILED", 1)):
            with self.assertRaises(SystemExit):
                bp.verify(lines, bad)
