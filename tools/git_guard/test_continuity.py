"""Guard the #150 continuity batch without any client or model requests."""
from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import continuity as batch
import conversation
from flow.features import parser, query
from flow.features.catalog import ROOT
from flow.features.dispatch import ticket
import issues
from lifecycle import dependencies, schema
from thread_titles import PLAN, catalog


BASE = "a" * 40


def issue(n):
    key = batch.LINES[n].feature
    kind, marker = ("test", "Scenario") if n == 240 else ("delivery", "Feature")
    return dict(number=n, state="open", body=f"Work-{marker}: {key}\n",
                issue_dependencies_summary={"blocked_by": 0},
                labels=[{"name": f"type:{kind}"}, {"name": "status:ready"}])


def task(n):
    v = batch.LINES[n]
    data = dict(issue=n, branch=v.branch, scope=list(v.scope), depends=[BASE], base=BASE,
                status="ready", owner=v.name, goal=v.feature, acceptance="offline",
                next="review", evidence="counts", risks="unverified integration")
    if n != 240:
        data["feature_plan"] = ticket(BASE, v.feature, n, v.scope)
    return data


def output(names):
    return "\n".join(f"test unit::nested::{name} ... ok" for name in sorted(names))


class ContinuityPlan(unittest.TestCase):
    def test_stage_scope_join_and_cases(self):
        stages = catalog(PLAN.read_text())
        plan = (ROOT / "engineering/CONTINUITY-PLAN.md").read_text()
        self.assertEqual(list(batch.LINES), list(range(233, 241)))
        prior = set()
        for n, v in batch.LINES.items():
            self.assertEqual(stages[n][0], "P2-" + "BX BY BZ CA CB CC CD CE".split()[n-233])
            self.assertEqual(v.name, f"W{n-232}")
            self.assertTrue(set(v.join) <= prior)
            self.assertEqual(n == 240, v.branch.startswith("test/"))
            self.assertTrue(all(p.startswith(("core/", "adapters/", "runtime/")) for p in v.scope))
            self.assertFalse(any(p.endswith("Cargo.toml") for p in v.scope))
            row, = [r for r in plan.splitlines() if r.startswith(f"| {v.name} [#{n}]")]
            self.assertIn(f"| {v.feature} |", row)
            join = "、".join(v.join) or "无"
            cases = "、".join(f"S{i:02d}" for i in v.cases)
            self.assertIn(f"| {join} | {cases} |", row)
            if n == 240:
                self.assertTrue(all(p.startswith(("core/tests/", "adapters/acp/tests/")) for p in v.scope))
                self.assertEqual(prior, set(v.join))
                self.assertEqual(v.cases, tuple(range(1, 11)))
            prior.add(v.name)

    def test_seven_tickets_and_test_drift(self):
        args = parser().parse_args(["plan", "--continuity", "--dispatch"])
        with patch("lifecycle.active", return_value=[]), \
                patch("flow.features.dispatch.baseline", return_value=BASE), \
                patch("flow.features.dispatch.open_prs", return_value={}), \
                patch("flow.features.dispatch.related", return_value=[]), \
                patch("issues.live", side_effect=issue) as live:
            data = query(args)["plan"]
            self.assertEqual(live.call_count, 8)
            self.assertFalse(data["conflicts"])
            self.assertEqual(len(data["lines"]), 8)
            self.assertEqual(set(data["tickets"].values()),
                             {task(n)["feature_plan"] for n in range(233, 240)})
            live.side_effect = lambda n: dict(issue(n), labels=issue(233)["labels"]) if n == 240 else issue(n)
            with self.assertRaises(ValueError):
                query(args)
            live.side_effect = issue
            for flags in (["--conversation"], ["--line", batch.proposals()[0]]):
                with self.assertRaises(ValueError):
                    query(parser().parse_args(["plan", "--continuity", *flags]))

    def test_scope_role_marker_and_base(self):
        for n, line in batch.LINES.items():
            data = task(n)
            schema(data, line.branch)
            key = "" if n == 240 else line.feature
            issues.feature_link(issue(n), key)
            for drift in (dict(issue(n), labels=issue(240 if n != 240 else 233)["labels"]),
                          dict(issue(n), body=issue(n)["body"] + "Work-Feature: CHAT-007"),
                          dict(issue(n), body="Work-Scenario: CHAT-021")):
                with self.assertRaises(SystemExit):
                    issues.feature_link(drift, key)
            for changed in (dict(scope=["core/"]), dict(depends=[]), dict(depends=["b" * 40]),
                            dict(branch=line.branch + "-other"), dict(feature_plan="CHAT-021:bad")):
                candidate = dict(data, **changed)
                with self.assertRaises(SystemExit):
                    schema(candidate, candidate["branch"])
            with self.assertRaises(ValueError):
                conversation.dispatch_key(n, issue(n), line.feature, {"core/"})

    def test_exact_rework_tickets_and_occupancy(self):
        from lifecycle import no_overlap
        actual = "74251ba9d6915b4e3a3415b0441acba46acc30bf"
        for n, added in ((237, "core/src/ledger.rs"), (239, "core/src/compose/ports.rs")):
            line = batch.LINES[n]
            self.assertEqual([n], [k for k, v in batch.LINES.items() if added in v.scope])
            old = [p for p in line.scope if p != added]
            original = dict(task(n), base=actual, depends=[actual], scope=old,
                            feature_plan=ticket(actual, line.feature, n, old))
            with self.assertRaises(SystemExit):
                schema(original, line.branch)
            new = batch.rework_scope(original)
            self.assertEqual(original["scope"], old)
            self.assertEqual(set(new["scope"]) - set(old), {added})
            self.assertEqual(new["feature_plan"], ticket(actual, line.feature, n, line.scope))
            schema(new, line.branch)
            self.assertIs(batch.rework_scope(new), new)
            for drift in (dict(scope=old + ["core/"]), dict(branch="feature/1-other"),
                          dict(depends=[]), dict(feature_plan=new["feature_plan"]),
                          dict(base=BASE, depends=[BASE], feature_plan=ticket(BASE, line.feature, n, old))):
                bad = dict(original, **drift)
                self.assertIs(batch.rework_scope(bad), bad)
            with self.assertRaisesRegex(SystemExit, "范围冲突"):
                no_overlap(dict(task(233), scope=[added]), [original])
            no_overlap(task(233), [original])
            with tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                path = root / f"engineering/tasks/{line.branch}.json"
                path.parent.mkdir(parents=True)
                for invalid in (original, dict(new, feature_plan=original["feature_plan"])):
                    path.write_text(json.dumps(invalid))
                    with self.assertRaises(SystemExit):
                        batch.selected(root, line=line.name)
                path.write_text(json.dumps(new))
                self.assertEqual(batch.selected(root, line=line.name), [line])

    def test_prior_records_stop_dispatch_before_live_requests(self):
        from lifecycle import active, record
        base = "74251ba9d6915b4e3a3415b0441acba46acc30bf"
        with tempfile.TemporaryDirectory() as directory:
            listing = b""
            old_tasks = []
            for n, added in ((237, "core/src/ledger.rs"), (239, "core/src/compose/ports.rs")):
                line = batch.LINES[n]
                scope = [p for p in line.scope if p != added]
                original = dict(task(n), base=base, depends=[base], scope=scope,
                                feature_plan=ticket(base, line.feature, n, scope))
                old_tasks.append(original)
                root = Path(directory) / str(n)
                path = root / record(line.branch)
                path.parent.mkdir(parents=True)
                path.write_text(json.dumps(original))
                listing += f"worktree {root}\0branch refs/heads/{line.branch}\0\0".encode()
            with patch("lifecycle.git", return_value=listing), patch("lifecycle.exists", return_value=False), \
                    patch("flow.features.dispatch.baseline", side_effect=AssertionError("late conflict")):
                for spec in ("SESSION-004@963=core/src/ledger.rs", "CHAT-010@963=core/src/compose/ports.rs"):
                    with self.subTest(spec=spec), self.assertRaisesRegex(ValueError, "写入范围冲突"):
                        query(parser().parse_args(["plan", "--dispatch", "--line", spec]))
                self.assertEqual(list(active(inventory=True)), old_tasks)

    def test_w8_uses_same_fresh_main_rule_as_functional_lines(self):
        with patch("lifecycle.ancestor", return_value=True), patch("lifecycle.value", return_value=BASE):
            for number in (233, 240):
                dependencies(task(number), "main", "HEAD", starting=True)
                old = dict(task(number), base="b" * 40, depends=["b" * 40])
                with self.assertRaisesRegex(SystemExit, "最新 main"):
                    dependencies(old, "main", "HEAD", starting=True)
                dependencies(old, "main", "HEAD")

    def test_partial_and_complete_are_separate(self):
        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(StringIO()):
            root = Path(tmp)
            self.assertEqual(batch.selected(root), [])
            with self.assertRaises(SystemExit):
                batch.selected(root, complete=True)
            for n, line in batch.LINES.items():
                record = root / f"engineering/tasks/{line.branch}.json"
                record.parent.mkdir(parents=True, exist_ok=True)
                record.write_text(json.dumps(task(n)))
                self.assertEqual(batch.selected(root, line=line.name), [line])
            self.assertEqual(len(batch.selected(root, complete=True)), 8)
            record.write_text(json.dumps(dict(task(n), base="b" * 40, depends=["b" * 40])))
            with self.assertRaisesRegex(SystemExit, "基线不一致"):
                batch.selected(root, complete=True)
            record.write_text(json.dumps(dict(task(n), status="active")))
            with self.assertRaises(SystemExit):
                batch.selected(root, complete=True)

    def test_package_counts_and_failure_controls(self):
        groups = batch.matrix(batch.LINES.values())
        self.assertEqual({k: len(v) for k, v in groups.items()},
                         {"records": 28, "mock-acp": 8, "mock-codex": 2})
        self.assertIn("w3_s03_normal", groups["mock-codex"])
        self.assertIn("w8_s03_normal", groups["records"])
        for names in groups.values():
            ok = output(names)
            self.assertEqual(batch.verify(names, ok), len(names))
            for bad in ("", ok + "\n" + ok, ok.replace("ok", "ignored", 1),
                        ok.replace("ok", "FAILED", 1), ok.split("\n", 1)[1]):
                with self.assertRaises(SystemExit):
                    batch.verify(names, bad)
        with patch.object(batch, "selected", return_value=[batch.LINES[235]]), \
                patch.object(batch.subprocess, "run") as run, redirect_stdout(StringIO()):
            run.side_effect = lambda cmd, **kw: subprocess.CompletedProcess(
                cmd, 0, output(batch.matrix([batch.LINES[235]]).get(cmd[cmd.index("-p") + 1], set())))
            batch.run(line="W3")
            self.assertEqual(run.call_count, 3)
            run.side_effect = None
            run.return_value = subprocess.CompletedProcess([], 1, output(groups["mock-codex"]))
            with self.assertRaises(subprocess.CalledProcessError):
                batch.run(line="W3")

    def test_cross_package_duplicate_rejected_even_when_all_expected_cases_pass(self):
        for lines in (list(batch.LINES.values()), [batch.LINES[235]]):
            groups = batch.matrix(lines)

            def extra(cmd, **kw):
                crate = cmd[cmd.index("-p") + 1]
                text = output(groups.get(crate, set()))
                if crate == "mock-acp":
                    text += "\ntest misplaced::w3_s03_normal ... ok"
                return subprocess.CompletedProcess(cmd, 0, text)

            with patch.object(batch, "selected", return_value=lines), \
                    patch.object(batch.subprocess, "run", side_effect=extra), redirect_stdout(StringIO()):
                with self.assertRaisesRegex(SystemExit, "错误的包"):
                    batch.run()

    def test_online_claim_rechecks_remote_main_and_open_pr_before_writing(self):
        for n in (233, 240):
            item, data = issue(n), task(n)
            with patch("issues.live", return_value=item), patch("issues.transition") as change, \
                    patch("flow.features.dispatch.require_free") as free, \
                    patch("flow.features.dispatch.baseline", return_value="c"*40) as base:
                with self.assertRaises(SystemExit):
                    issues.claim(n)
                with self.assertRaises(SystemExit):
                    issues.claim(n, data)
                free.assert_called_once_with({n})
                base.return_value = BASE
                free.side_effect = ValueError("open PR")
                with self.assertRaises(SystemExit):
                    issues.claim(n, data)
                change.assert_not_called()
                free.side_effect = None
                issues.claim(n, data)
                change.assert_called_once_with(item, "in-progress")

    def test_resume_test_uses_original_record_and_same_online_guards(self):
        item, data = issue(240), task(240)
        with tempfile.TemporaryDirectory() as d, patch("issues.live", return_value=item), \
                patch("issues.transition") as change, patch("lifecycle.active", return_value=[]), \
                patch("guard.value", return_value=data["branch"]) as branch, \
                patch("lifecycle.record", return_value=str(Path(d) / "record.json")), \
                patch("flow.features.dispatch.require_free"), \
                patch("flow.features.dispatch.baseline", return_value="b"*40) as base:
            file = Path(d) / "record.json"
            with self.assertRaises(SystemExit):
                issues.resume_claim(240)
            file.write_text(json.dumps(data))
            with self.assertRaisesRegex(SystemExit, "主线已变化"):
                issues.resume_claim(240)
            base.return_value = BASE
            branch.return_value = "main"
            with self.assertRaises(SystemExit):
                issues.resume_claim(240)
            change.assert_not_called()
            branch.return_value = data["branch"]
            issues.resume_claim(240)
            change.assert_called_once_with(item, "in-progress")
