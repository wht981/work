"""Offline rehearsals. Only temporary Git repositories can be reclaimed here."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import test_archive
from flow.archive import command, retire
from test_archive import BRANCH


class Return(unittest.TestCase):
    def setUp(self):
        f = test_archive.Archive()
        self.addCleanup(f.doCleanups)
        f.setUp()
        self.f, self.git = f, f.git
        self.home = tempfile.TemporaryDirectory()
        self.addCleanup(self.home.cleanup)
        os.environ["HOME"] = self.home.name
        self.main = Path.cwd()
        self.path = self.main / "agent"
        self.git("worktree", "add", "-q", str(self.path), BRANCH)
        self.root = self.main / ".git"
        (self.root / "work-policy").mkdir()
        self.route = ("owner", "generation1")
        self.expect_owner = "owner"
        for name, kwargs in [
            ("trusted", dict(return_value=self.root)),
            ("route", dict(side_effect=lambda _: self.route)),
            ("relay.identity", dict(side_effect=lambda: self.expect_owner)),
            ("sync.current", dict(return_value=f.main)),
            ("preview.relay", dict(return_value={})),
            ("preview.online_state", dict(return_value=(f.remote, {BRANCH: [f.pr]}))),
            ("api", dict(side_effect=lambda s: [] if s.startswith("pulls") else
                         dict(state="closed", state_reason="completed"))),
            ("idle", {}), ("GRACE", dict(new=0))
        ]:
            mock = patch("flow.archive.retire." + name, **kwargs)
            mock.start()
            self.addCleanup(mock.stop)

    def release(self, cancel=False):
        os.chdir(self.path)
        try:
            retire.release(self.f.head, cancel)
        finally:
            os.chdir(self.main)

    def preserved(self):
        out = retire.collect()
        self.assertTrue(self.path.is_dir())
        self.assertEqual(self.git("-C", str(self.path), "rev-parse", "HEAD"), self.f.head)
        return out

    def test_background_only_after_release_and_landing(self):
        self.assertEqual(self.preserved(), {})
        self.release()
        with patch.object(retire, "GRACE", 120):
            self.preserved()
        with patch('flow.archive.watch.scan', return_value=dict(online=True, branches={})):
            self.assertEqual(command(["--background"]), 0)
        self.assertFalse(self.path.exists())
        self.assertEqual(self.git("rev-parse", BRANCH), self.f.head)
        self.assertNotIn(BRANCH, self.git("worktree", "list"))
        journal, = Path(self.home.name).rglob("record.json")
        data = json.loads(journal.read_text())
        self.assertEqual(data["state"], "retired")
        self.assertFalse((journal.parent / "files/.git").exists())
        self.assertEqual((journal.parent / "files/sample").read_text(), "original\n")
        self.assertEqual(self.git("rev-parse", data["anchor"]), self.f.head)
        self.assertEqual(retire.collect(), {})

    def test_identity_cancel_generation(self):
        self.expect_owner = "other"
        with self.assertRaises(ValueError):
            self.release()
        self.expect_owner = "owner"
        self.release()
        self.release(True)
        self.assertFalse(self.preserved())
        self.release()
        self.route = ("new", "generation2")
        self.preserved()

    def test_ignored_untracked_dirty_locked_in_use(self):
        self.release()
        for name in ("ignored", "local", "sample"):
            p = self.path / name
            p.write_text("private")
            self.preserved()
            self.assertEqual(p.read_text(), "private")
            if name == "sample":
                p.write_text("original\n")
            else:
                p.unlink()
        self.git("worktree", "lock", self.path)
        self.preserved()
        self.git("worktree", "unlock", self.path)
        with patch.object(retire, "idle", side_effect=ValueError):
            self.preserved()

    def test_ambiguous_or_partial_or_no_recovery(self):
        self.release()
        self.f.pr["final"] = False
        self.preserved()
        self.f.pr["final"] = True
        with patch.object(retire.preview, "online_state", side_effect=OSError):
            self.preserved()
        with patch.object(retire.preview, "relay", side_effect=ValueError):
            self.preserved()
        with patch.object(retire, "api", return_value={"state": "open"}):
            self.preserved()
        with patch.object(retire.snapshot, "save", side_effect=OSError):
            self.preserved()
        self.f.remote[BRANCH] = self.f.main
        self.preserved()

    def test_occupancy_after_move_returns_original(self):
        self.release()
        def late(path, admin):
            if path.name == "stage":
                (path / "ignored").write_text("late write")
                # The writer already closed. The process scan reports idle.
        with patch.object(retire, "idle", side_effect=late):
            self.preserved()
        self.assertEqual((self.path / "ignored").read_text(), "late write")
        self.assertFalse(retire.collect())

    def test_moved_head_or_swapped_registration_is_not_released(self):
        self.release()
        self.git("-C", self.path, "commit", "--allow-empty", "-qm", "more")
        retire.collect()
        self.assertTrue(self.path.is_dir())
        self.git("worktree", "move", self.path, "still-working")
        retire.collect()
        self.assertTrue(Path("still-working/sample").is_file())

    def test_alias_environment_is_not_carried_into_main_worker(self):
        self.release()
        os.chdir(self.path)
        try:
            with patch.dict(os.environ, {"GIT_DIR": "old"}), patch.object(
                    retire.sync, "common", return_value=self.root), patch("subprocess.run") as run:
                retire.background()
                self.assertNotIn("GIT_DIR", run.call_args.kwargs["env"])
                self.assertEqual(self.main, run.call_args.kwargs["cwd"])
        finally:
            os.chdir(self.main)

    def test_process_check(self):
        # Test lsof framing separately from the simulated owner check.
        import subprocess
        with patch("subprocess.run", return_value=subprocess.CompletedProcess(
                [], 0, b"p132\0\nfcwd\0n" + os.fsencode(self.path) + b"/file\0", b"")):
            with self.assertRaises(ValueError):
                REAL_IDLE(self.path, self.root)
        with patch("subprocess.run", side_effect=FileNotFoundError):
            with self.assertRaises(FileNotFoundError):
                REAL_IDLE(self.path, self.root)


REAL_IDLE = retire.idle


class Installed(unittest.TestCase):
    def test_registered_owner_uses_shared_cli(self):
        import test_guard
        f = test_guard.GitPolicy()
        self.addCleanup(f.doCleanups)
        f.setUp()
        f.env.pop("WORK_KIMI_ID", None)
        f.env["CODEX_THREAD_ID"] = "11111111-2222-3333-4444-555555555555"
        f.git("switch", "-c", "p0/11-f-validation")
        f.task()
        f.stage("engineering/p0/F/HANDOFF.md")
        f.git("commit", "-m", "docs: fixture")
        head = f.git("rev-parse", "HEAD")
        f.git("switch", "main")
        f.git("worktree", "add", "owner", "p0/11-f-validation")
        args = ["-C", "owner", "work", "lifecycle", "archive"]
        self.assertIn("已交还", f.git(*args, "--release", head))
        self.assertIn("已撤销", f.git(*args, "--withdraw", head))
