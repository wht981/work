"""Only fresh synthetic repositories. No user git config, network or shared ledger."""
import io
import json
import os
from contextlib import redirect_stderr
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from flow.backup import command, preview
from flow.backup.drill import rehearse
from lifecycle import record


class Exercise(unittest.TestCase):
    def test_isolated_lifecycle(self):
        result = rehearse()
        self.assertEqual((result["claims"], result["sends"], result["behind"]), (1, 1, 12))
        self.assertTrue(result["resumed"] and result["unauthorized_refused"] and result["dirty_refused"])
        self.assertNotEqual(result["synchronized_from"], result["synchronized_to"])
        self.assertEqual(result["short_risk"], "L2")
        self.assertTrue(result["incompatible_after_one"])
        self.assertEqual(result["conflict"], "plan.md")
        self.assertEqual(result["after_timeout"], "unknown")
        self.assertEqual(result["candidate"], result["readback"])

    def test_no_target_or_write_flags(self):
        with redirect_stderr(io.StringIO()):
            for args in (["--online", "--rehearse"], ["--rehearse", "main"], ["--remote", "origin"],
                         ["--push"], ["--force"], ["--sync"]):
                with self.assertRaises(SystemExit):
                    command(args)


class Preview(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        env = patch.dict(os.environ, preview.isolated(root), clear=True)
        env.start()
        self.addCleanup(env.stop)
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(root)
        self.git("init", "-qb", "main")
        self.base = self.commit("plan.md", "base")
        self.name = "feature/501-sample"
        self.git("switch", "-qc", self.name)
        self.task = dict(issue=501, branch=self.name, base=self.base, owner="fixture",
                         status="ready", depends=[self.base], goal="plan", acceptance="inspect",
                         scope=["plan.md"], evidence="result", risks="none", next="review")
        self.path = record(self.name)
        self.commit(self.path, json.dumps(self.task))
        self.head = self.commit("plan.md", "local")
        self.git("remote", "add", "origin", "https://github.com/wht981/work.git")

    def git(self, *args):
        return subprocess.check_output(["git", *args], text=True).strip()

    def commit(self, name, contents):
        path = Path(name)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents)
        self.git("add", "--", name)
        self.git("commit", "-qm", "test: fixture")
        return self.git("rev-parse", "HEAD")

    def online(self, remote):
        def ref(branch, rev):
            return dict(ref="refs/heads/" + branch, object=dict(type="commit", sha=rev))
        responses = {"git/ref/heads/main": ref("main", self.base),
                     "git/matching-refs/heads/" + self.name: [ref(self.name + "-other", self.head)],
                     "issues/501": dict(number=501, state="open", labels=[{"name": "status:in-progress"}],
                                        issue_dependencies_summary={"blocked_by": 0})}
        if remote:
            responses["git/matching-refs/heads/" + self.name].append(ref(self.name, remote))
        with patch.object(preview, "api", side_effect=responses.__getitem__):
            return preview.inspect(True)

    def test_backup_relations_and_exact_remote(self):
        for oid, expected in ((None, "no-remote"), (self.base, "local-only"),
                              (self.head, "backed-up"), ("9"*40, "unknown")):
            data = self.online(oid)
            self.assertEqual(data["backup"]["state"], expected)
            self.assertEqual(data["claim"]["status"], "in-progress")
        self.git("switch", "-qc", "other")
        ahead = self.commit("extra", "ahead")
        self.git("switch", "-q", "main")
        side = self.commit("plan.md", "other")
        self.git("switch", "-q", self.name)
        self.assertEqual(self.online(ahead)["backup"]["state"], "remote-ahead")
        data = self.online(side)
        self.assertEqual(data["backup"]["state"], "diverged")
        self.assertEqual(data["impact"]["overlap"], ["plan.md"])
        self.assertEqual(data["impact"]["merge"]["state"], "conflict")

    def test_offline_and_timeout_never_confirm_backup(self):
        self.git("update-ref", "refs/remotes/origin/" + self.name, self.head)
        with patch.object(preview, "api", side_effect=subprocess.TimeoutExpired("gh", 30)) as query:
            report = preview.inspect()
            query.assert_not_called()
            self.assertEqual(report["backup"]["state"], "unknown")
            self.assertEqual(report["backup"]["tracking"]["state"], "backed-up")
            self.assertEqual(preview.inspect(True)["remote"]["source"], "unknown")
            self.git("remote", "set-url", "--push", "origin", "https://example.invalid/fork")
            self.assertEqual(preview.inspect(True)["remote"]["source"], "unknown")
            self.assertEqual(query.call_count, 1)

    def test_read_only_from_dirty_task_and_invalid_dependency(self):
        self.git("switch", "-q", "main")
        self.commit("new.md", "upstream")
        self.git("switch", "-q", self.name)
        Path("draft").write_text("never touch")
        Path(self.path).write_text(json.dumps(dict(self.task, depends=[self.head])))
        def snapshot():
            files = sorted((str(f), f.read_bytes()) for f in Path(".").rglob("*") if f.is_file())
            return files, self.git("show-ref")
        before = snapshot()
        report = preview.inspect()
        self.assertFalse(report["impact"]["valid"])
        self.assertTrue(report["dirty"])
        self.assertEqual(report["next"], "review")
        self.assertEqual(report["impact"]["merge"]["state"], "clean")
        self.assertEqual(before, snapshot())

    def test_pending_on_new_version_no_private_fields(self):
        ledger = Path(".git/work-relay")
        ledger.mkdir()
        case = dict(target=self.name, source="feature/502-origin", level="block",
                    events=[dict(action="pass", sha=self.base, note="do not print")])
        route = dict(thread="private-thread", branch=self.name)
        (ledger / "ledger.json").write_text(json.dumps(dict(v=1, routes={"501": route}, cases={"x": case})))
        report = preview.inspect()
        self.assertEqual(report["relay"]["pending"]["x"]["state"], "stale")
        self.assertTrue(report["relay"]["bound"])
        self.assertNotIn("private-thread", str(report))
        self.assertNotIn("do not print", str(report))

    def test_version_drift_aborts(self):
        snap = preview.pin()
        with patch.object(preview, "pin", side_effect=[snap, (*snap[:-1], ["MERGE_HEAD"])]):
            with self.assertRaises(ValueError):
                preview.inspect()
