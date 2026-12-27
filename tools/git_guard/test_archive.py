"""Commit and file evidence from disposable, network-free repositories only."""
import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from flow.archive import command
from flow.archive.drill import rehearse, scope
from flow.archive.preview import assess, inspect, online_state, preview
from flow.permit import apply

BRANCH = "feature/942-demo"


class Archive(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.root)
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", HOME=tmp.name,
                   GIT_AUTHOR_NAME="Fixture", GIT_AUTHOR_EMAIL="dev@example.org",
                   GIT_COMMITTER_NAME="Fixture", GIT_COMMITTER_EMAIL="dev@example.org")
        isolation = patch.dict(os.environ, env, clear=True)
        isolation.start()
        self.addCleanup(isolation.stop)
        self.git("init", "-qb", "main")
        Path(".gitignore").write_text("ignored\n")
        self.git("add", ".gitignore")
        self.git("commit", "-qm", "base")
        base = self.git("rev-parse", "HEAD")
        self.git("switch", "-qc", BRANCH)
        task = dict(branch=BRANCH, issue=942, owner="developer", goal="feature", acceptance="sample",
                    base=base, scope=["sample"], depends=[], status="ready", evidence="tests",
                    risks="offline", next="review")
        path = Path("engineering/tasks", BRANCH + ".json")
        path.parent.mkdir(parents=True)
        path.write_text(json.dumps(task))
        Path("sample").write_text("original\n")
        self.git("add", "sample", str(path))
        self.git("commit", "-qm", "branch")
        self.head = self.git("rev-parse", "HEAD")
        self.git("switch", "-q", "main")
        self.git("merge", "--squash", BRANCH)
        self.git("commit", "-qm", "landing with no PR suffix")
        self.main = self.git("rev-parse", "HEAD")
        self.pr = dict(number=94, state="closed", final=True, updated=1,
                       head=self.head, merged=self.main)
        self.remote = dict(main=self.main, **{BRANCH: self.head})

    def git(self, *args):
        return subprocess.check_output(["git", *args], text=True, stderr=subprocess.DEVNULL).strip()

    def read(self):
        with patch("flow.archive.preview.online_state", return_value=(self.remote, {BRANCH: [self.pr]})), \
                patch("flow.archive.preview.relay", return_value={}):
            return preview([BRANCH], True)["rows"][0]

    def test_squash_partial_extra_commit_and_wrong_patch(self):
        row = self.read()
        self.assertEqual((row["delivery"], row["objects"]["remote"]), ("squash", "archive_first"))
        self.assertEqual(row["objects"]["worktree"], "absent")
        self.pr["final"] = False
        self.assertEqual(self.read()["objects"]["local"], "keep")
        self.pr["final"] = True
        self.git("switch", "-q", BRANCH)
        self.git("commit", "-qm", "additional", "--allow-empty")
        after = self.read()
        self.assertEqual(after["delivery"], "post_merge")
        self.assertIn("unique_commits", after["reasons"])
        self.assertEqual(after["localOnly"], 1)
        self.assertNotEqual(after["plan"], row["plan"])
        self.pr["head"] = self.git("rev-parse", "main^")
        self.assertIn("incomplete_proof", self.read()["reason"])

    def test_anchor_requires_exact_direct_ref_and_original_head(self):
        ref = f"refs/archive/work/{BRANCH}/{self.head}"

        def check(expected):
            row = self.read()
            self.assertEqual(row["anchor"], ref if expected else None)
            for target in ("local", "remote"):
                self.assertEqual(row["objects"][target], "recoverable" if expected else "archive_first")

        self.git("update-ref", ref + "/other", self.head)
        check(False)
        self.git("update-ref", "-d", ref + "/other")
        self.git("symbolic-ref", ref, "refs/heads/" + BRANCH)
        check(False)
        self.git("symbolic-ref", "--delete", ref)
        self.git("update-ref", ref, self.main)
        check(False)
        self.git("update-ref", ref, self.head)
        check(True)

    def test_read_only_rechecks_ignored_untracked_locked_and_tracked(self):
        self.git("worktree", "add", "-q", "tree", BRANCH)
        self.git("update-ref", "refs/archive/work/" + BRANCH + "/" + self.head, self.head)
        clean = self.read()
        self.assertEqual(clean["objects"]["worktree"], "recoverable")
        self.assertEqual(clean["objects"]["local"], "worktree_first")
        for name in ("ignored", "untracked", "sample"):
            Path("tree", name).write_text("leave me")
        self.git("worktree", "lock", "tree")
        index = Path(self.git("-C", "tree", "rev-parse", "--absolute-git-dir"), "index")
        before = (self.git("show-ref"), index.read_bytes(), index.stat().st_mtime_ns)
        dirty = self.read()
        self.assertEqual((self.git("show-ref"), index.read_bytes(), index.stat().st_mtime_ns), before)
        self.assertNotEqual(clean["plan"], dirty["plan"])
        self.assertTrue({"ignored", "untracked", "tracked", "unsafe_worktree"} <= set(dirty["reasons"]))
        self.assertEqual(set(dirty["objects"].values()), {"blocked"})
        self.assertEqual(Path("tree/sample").read_text(), "leave me")

    def test_missing_facts_block_and_age_is_not_delivery(self):
        with patch("flow.archive.preview.online_state", side_effect=OSError):
            row = preview([BRANCH], True)["rows"][0]
        self.assertEqual(row["objects"]["remote"], "unknown")
        self.assertEqual(row["objects"]["local"], "blocked")
        old = assess(BRANCH, {"main": (self.main, 1), BRANCH: (self.head, 1)}, self.remote,
                     {BRANCH: [dict(self.pr, merged=None)]}, [], set(), 10000000)
        self.assertTrue(old["idle90d"])
        self.assertEqual(old["delivery"], "closed_unmerged")
        self.assertEqual(old["objects"]["local"], "blocked")
        self.assertEqual(inspect(BRANCH, self.main, self.head, [self.pr]*2)["reason"], "ambiguous_pr")
        self.remote["main"] = self.head
        self.assertIn("offline_or_main_drift", self.read()["reasons"])

    def test_branch_head_and_landing_do_not_depend_on_title(self):
        repo = dict(full_name="wht981/work")
        pull = dict(head=dict(repo=repo, ref=BRANCH, sha=self.head), base=dict(repo=repo, ref="main"),
                    state="closed", merged_at="2026-12-25", merge_commit_sha=self.main,
                    body="Refs #942", updated_at="2026-12-25T00:00:00Z", number=94)
        refs = [dict(ref="refs/heads/"+k, object=dict(type="commit", sha=v)) for k,v in self.remote.items()]
        with patch("flow.archive.preview.api", return_value=refs), patch("flow.archive.preview.pages", return_value=[pull]):
            remote, rows = online_state()
        self.assertEqual(remote, self.remote)
        self.assertEqual(inspect(BRANCH, self.main, self.head, rows[BRANCH])["delivery"], "partial")


class Rehearsal(unittest.TestCase):
    def test_missing_authority_changed_head_or_files_and_wrong_object(self):
        old = "a"*40
        snapshot = dict(head=old, anchor=old, local=old, remote=old, worktree=old,
                        changes={}, occupied=False, unique=False, online=True)
        permit = scope("remove", "worktree", snapshot)
        ledger = {}
        with self.assertRaises(SystemExit):
            apply(ledger, "consume", "first", permit, 1)
        apply(ledger, "record", "first", permit, 1, 8, "fixture/1")
        for changed in (dict(anchor=None), dict(online=False), dict(occupied=True),
                        dict(unique=True), dict(changes={"ignored": 1}), dict(local="b"*40)):
            with self.assertRaises(ValueError):
                scope("remove", "worktree", dict(snapshot, **changed))
        for wrong in (scope("remove", "remote", snapshot),
                      scope("remove", "worktree", dict(snapshot, remote="b"*40))):
            with self.assertRaises(SystemExit):
                apply(ledger, "consume", "first", wrong, 2)
        self.assertEqual(apply(ledger, "consume", "first", permit, 2), "consumed")
        with self.assertRaises(SystemExit):
            apply(ledger, "consume", "first", permit, 2)

    def test_restores_all_three_once_after_missing_receipts(self):
        saved = rehearse()["archive"]
        events = saved["events"]
        self.assertEqual(len(events), 6)
        self.assertEqual(len({e["approval"] for e in events}), 6)
        self.assertEqual([e["after"] for e in events], [None]*3 + [saved["head"]]*3)
        self.assertTrue(all(e["result"] == "verified_after_timeout" for e in events))

    def test_no_actual_target_or_apply_flag(self):
        with contextlib.redirect_stderr(io.StringIO()):
            for args in (["--apply"], ["--drill","--online"], ["--drill","--branch",BRANCH]):
                with self.assertRaises(SystemExit):
                    command(args)
