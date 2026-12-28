"""Only disposable repositories, including the simulated upstream and archive home."""
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import unittest
from unittest.mock import patch

import guard
import test_guard
from flow.archive import snapshot, watch


BRANCH = "p0/11-f-validation"


class Tracking(unittest.TestCase):
    def test_unconditional_prune_of_preexisting_branch(self):
        zero = '0' * 40
        ref = 'refs/remotes/origin/' + BRANCH
        for exists in (False, True):
            with patch('sys.stdin', io.StringIO(f'{zero} {zero} {ref}\n')), \
                    patch.object(guard, 'exists', return_value=exists), \
                    patch.object(watch, 'remember_tracking') as remember:
                guard.check_refs("prepared")
                self.assertEqual(remember.called, exists)


class Published(unittest.TestCase):
    def setUp(self):
        f = self.fixture = test_guard.GitPolicy()
        self.addCleanup(f.doCleanups)
        f.setUp()
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name)
        f.env["HOME"] = str(self.home)
        self.git = f.git
        self.git("switch", "-c", BRANCH)
        f.task()
        f.stage("engineering/p0/F/HANDOFF.md")
        self.git("commit", "-m", "docs: local")
        self.head = self.git("rev-parse", "HEAD")
        self.git("update-ref", "-d", "refs/remotes/origin/" + BRANCH)

    def publish(self):
        self.git("push", "origin", "HEAD:" + BRANCH)

    def remove_upstream(self):
        self.git("-C", "sink.git", "update-ref", "-d", "refs/heads/" + BRANCH)

    def test_no_silent_publication_without_tracking(self):
        self.git("push", self.git("remote", "get-url", "origin"), "HEAD:" + BRANCH, error="读写地址一致")
        self.git("config", "remote.origin.fetch", "+refs/heads/main:refs/remotes/origin/main")
        self.git("push", "origin", "HEAD:" + BRANCH, error="同名跟踪映射")
        self.git("config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*")
        self.git("config", "--add", "remote.origin.fetch", "^refs/heads/" + BRANCH)
        self.git("push", "origin", "HEAD:" + BRANCH, error="同名跟踪映射")
        self.git("config", "--replace-all", "remote.origin.fetch", "+refs/heads/*:refs/remotes/team/*")
        self.git("config", "--add", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*")
        self.git("push", "origin", "HEAD:" + BRANCH, error="同名跟踪映射")
        self.assertEqual("", self.git("ls-remote", "origin", "refs/heads/" + BRANCH))

    def test_prune_and_dirty_linked_tree(self):
        self.publish()
        self.git("switch", "main")
        self.git("worktree", "add", "agent", BRANCH)
        self.remove_upstream()
        self.git("fetch", "--prune", "origin")
        self.git("-C", "agent", "push", "origin", "HEAD:" + BRANCH, error="禁止自动重建")
        repo = self.fixture.repo
        agent = repo / "agent"
        doc = agent / "engineering/p0/F/HANDOFF.md"
        doc.write_text("draft")
        (agent / "untracked").write_text("unsaved")
        (repo / ".git/info/exclude").write_text("ignored\n")
        (agent / "ignored").write_text("private")
        self.git("worktree", "lock", "agent")
        before = self.git("-C", "agent", "status", "--porcelain", "--ignored")
        self.assertIn("!! ignored", before)
        self.fixture.env["GIT_DIR"] = self.git("-C", "agent", "rev-parse", "--absolute-git-dir")
        self.fixture.env["GIT_WORK_TREE"] = str(agent)
        result = json.loads(self.git("-C", "agent", "work", "lifecycle", "archive", "--protect"))
        row = result["branches"][BRANCH]
        self.assertEqual("saved", row["state"])
        self.assertEqual(self.head, self.git("rev-parse", row["anchor"]))
        self.assertEqual(self.head, self.git("rev-parse", "HEAD"))
        self.assertIn("远端缺失", self.git("-C", "agent", "work", "relay", "inbox"))
        bundle, = self.home.rglob("*.bundle")
        self.assertEqual(snapshot.digest(bundle), row["sha256"])
        self.assertEqual("draft", doc.read_text())
        self.assertEqual("private", (agent / "ignored").read_text())
        self.assertEqual("unsaved", (agent / "untracked").read_text())
        self.assertEqual(before, self.git("-C", "agent", "status", "--porcelain", "--ignored"))
        self.assertIn("locked", self.git("worktree", "list", "--porcelain"))
        self.assertEqual("", self.git("ls-remote", "origin", "refs/heads/" + BRANCH))

    def test_prompt_worker_and_reappearance(self):
        self.publish()
        self.remove_upstream()
        self.git("work", "sync", "--require-online")
        report = self.fixture.repo / ".git/work-policy/branch-watch/report.json"
        for _ in range(200):
            if report.exists() and json.loads(report.read_text())["branches"][BRANCH]["state"] == "saved":
                break
            time.sleep(.1)
        else:
            self.fail("automatic snapshot did not finish")
        self.assertIn("远端缺失", self.git("work", "prompt"))
        bundle, = self.home.rglob("*.bundle")
        before = bundle.stat()
        result = json.loads(self.git("work", "lifecycle", "archive", "--protect"))
        self.assertEqual("saved", result["branches"][BRANCH]["state"])
        self.assertEqual(before.st_ino, bundle.stat().st_ino)
        self.git("-C", "sink.git", "update-ref", "refs/heads/" + BRANCH, self.head)
        self.assertEqual({}, json.loads(self.git("work", "lifecycle", "archive", "--protect"))["branches"])
        self.assertNotIn("远端缺失", self.git("work", "prompt"))


class Snapshots(unittest.TestCase):
    def setUp(self):
        home = tempfile.TemporaryDirectory()
        repo = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.addCleanup(repo.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(repo.name)
        self.enter_env = patch.dict(os.environ, dict(HOME=home.name, GIT_CONFIG_GLOBAL=os.devnull,
                                    GIT_CONFIG_NOSYSTEM="1"))
        self.enter_env.start()
        self.addCleanup(self.enter_env.stop)
        for k in list(os.environ):
            if k.startswith("GIT_") and k not in ("GIT_CONFIG_GLOBAL", "GIT_CONFIG_NOSYSTEM"):
                os.environ.pop(k)
        self.home = Path(home.name)
        self.common = Path.cwd() / ".git"
        snapshot.run("init", "-q", "-b", "main")
        snapshot.run("config", "user.name", "test")
        snapshot.run("config", "user.email", "test@example.invalid")
        snapshot.run("commit", "--allow-empty", "-qm", "one")
        snapshot.run("switch", "-c", BRANCH)
        snapshot.run("commit", "--allow-empty", "-qm", "two")
        self.head = snapshot.run("rev-parse", "HEAD").decode().strip()
        (self.common / "work-policy").mkdir()

    def test_advance_during_validation_and_damaged_bundle(self):
        restore = snapshot.restore_test

        def advance(*args):
            restore(*args)
            snapshot.run("commit", "--allow-empty", "-qm", "concurrent")

        with patch.object(snapshot, "restore_test", side_effect=advance):
            with self.assertRaises((ValueError, subprocess.CalledProcessError)):
                snapshot.save(self.common, BRANCH, self.head)
        self.assertEqual(b"", snapshot.run("for-each-ref", "refs/archive"))
        new = snapshot.run("rev-parse", "HEAD").decode().strip()
        self.assertNotEqual(new, self.head)
        snapshot.save(self.common, BRANCH, new)
        bundle, = self.home.rglob("*-" + new + ".bundle")
        bundle.write_bytes(b"broken")
        with self.assertRaises(subprocess.CalledProcessError):
            snapshot.save(self.common, BRANCH, new)
        self.assertEqual(b"broken", bundle.read_bytes())

    def test_dangling_symbolic_anchor_is_never_replaced(self):
        anchor = "refs/archive/work/" + BRANCH + "/" + self.head
        snapshot.run("symbolic-ref", anchor, "refs/heads/absent")
        with self.assertRaises((ValueError, subprocess.CalledProcessError)):
            snapshot.save(self.common, BRANCH, self.head)
        self.assertEqual(b"refs/heads/absent", snapshot.run("symbolic-ref", anchor).strip())

    def test_conflicting_anchor_is_never_overwritten(self):
        anchor = "refs/archive/work/" + BRANCH + "/" + self.head
        snapshot.run("update-ref", anchor, "main")
        with self.assertRaises(ValueError):
            snapshot.save(self.common, BRANCH, self.head)
        self.assertEqual(snapshot.run("rev-parse", anchor), snapshot.run("rev-parse", "main"))

    def test_remote_main_missing_or_wrong_is_unknown(self):
        snapshot.run("remote", "add", "origin", "nonexistent")
        with patch.object(watch, "check_origin"), patch.object(watch, "common", return_value=self.common), \
                patch.object(watch, "current", return_value=self.head), \
                patch.object(watch.subprocess, "run") as ls:
            for output in (b"", b"1" * 40 + b"\trefs/heads/main\n", b"not a ref"):
                ls.return_value.stdout = output
                with self.assertRaises(ValueError):
                    watch.remote_heads()

    def test_offline_first_publish_and_lock(self):
        with patch.object(watch, "remote_heads", side_effect=OSError):
            self.assertFalse(watch.scan()["online"])
        with patch.object(watch, "remote_heads", return_value={}):
            self.assertEqual({}, watch.scan()["branches"])
            watch.check_creation(BRANCH)
            with (watch.directory() / "scan.lock").open("a") as f:
                watch.fcntl.flock(f, watch.fcntl.LOCK_EX)
                with self.assertRaises(BlockingIOError):
                    watch.scan()
        self.assertFalse(list(self.home.rglob("*.bundle")))
