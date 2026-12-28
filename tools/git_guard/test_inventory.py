"""Real isolated Git graph, stubbed origin/PR reads. No repository settings inherited."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from flow.inventory import collect, delta, encode, readers, signed
from flow.inventory.graph import missing, unique
from dashboard.common import REPO

CLI = str(Path(__file__).with_name("lifecycle.py"))
BRANCH = "feature/990-one"


class Inventory(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.addCleanup(os.chdir, Path.cwd())
        self.env = patch.dict(os.environ, {k: v for k, v in os.environ.items()
                                           if not k.startswith(("GIT_", "GH_"))}, clear=True)
        self.env.start()
        self.addCleanup(self.env.stop)
        os.environ.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        repo = self.root / "repo"
        repo.mkdir()
        os.chdir(repo)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "test")
        self.git("config", "user.email", "fixture@example.invalid")
        self.base = self.commit("base")
        self.git("switch", "-qc", BRANCH)
        self.one = self.commit("one")
        self.two = self.commit("two")
        self.git("switch", "-q", "main")
        self.git("branch", "legacy", self.two)
        self.git("update-ref", "refs/remotes/origin/" + BRANCH, self.two)
        self.git("remote", "add", "origin", "https://github.com/" + REPO + ".git")
        self.git("branch", "--set-upstream-to=origin/" + BRANCH, BRANCH)

    def git(self, *args):
        return subprocess.check_output(["git", *args], text=True).strip()

    def commit(self, name):
        Path("notes").write_text(name)
        self.git("add", "notes")
        self.git("commit", "-qm", "test: " + name)
        return self.git("rev-parse", "HEAD")

    def live(self, tips):
        with patch.object(readers, "origin", return_value=tips), patch.object(readers, "open_prs", return_value={}):
            return collect(True)

    def test_no_tree_ignored_detached_and_real_read_only(self):
        self.git("worktree", "add", "-q", "--detach", str(self.root / "other"), self.two)
        Path(".git/info/exclude").write_text("private-name\n")
        Path("private-name").write_text("sentinel")
        (self.root / "other" / "new material").write_text("draft")
        def snapshot():
            return (self.git("show-ref"), self.git("worktree", "list", "--porcelain"),
                    {p: (p.read_bytes(), p.stat().st_mtime_ns) for p in Path(".git").rglob("*")
                     if p.is_file() and p.name in {"index", "config", "HEAD", "FETCH_HEAD"}})
        before = snapshot()
        data = self.live({"main": self.base, BRANCH: self.one, "remote-only": self.base})
        self.assertEqual(before, snapshot())
        self.assertEqual(data["counts"], dict(local=3, worktrees=2, noTree=2, detached=1,
                                              remote=3, openPRs=0, unpublished=1))
        self.assertTrue(data["rows"]["main"]["tree"]["ignored"])
        self.assertNotIn("private-name", encode(data))
        self.assertNotIn(str(self.root), encode(data))
        self.assertNotIn("new material", encode(data))
        self.assertEqual(next(r for k, r in data["rows"].items()
                              if k.startswith(":detached:"))["tree"]["untracked"], 1)
        self.assertIsNone(data["rows"]["remote-only"]["head"])
        for branch in (BRANCH, "legacy"):
            row = data["rows"][branch]
            self.assertIsNone(row["tree"])
            self.assertEqual(row["unpublished"], [self.two])
        self.assertEqual(data["rows"][BRANCH]["upstreamDelta"], {"ahead": 1, "behind": 0})
        self.assertEqual(self.live({"main": self.base, "other": self.two})["counts"]["unpublished"], 0)

    def test_divergence_and_missing_objects(self):
        tip = self.commit("unrelated")
        data = self.live({"main": tip, BRANCH: tip})
        self.assertEqual(data["rows"][BRANCH]["remoteDelta"], {"ahead": 2, "behind": 1})
        self.assertEqual(data["rows"][BRANCH]["mainDelta"], {"ahead": 2, "behind": 1})
        self.assertIsNone(self.live({"main": tip, "other": "a"*40})["counts"]["unpublished"])
        with patch.object(readers, "origin", side_effect=OSError), patch.object(readers, "open_prs", side_effect=OSError):
            result = collect(True)
            self.assertEqual(result["sources"], {"origin": "unknown", "prs": "unknown"})
            self.assertIsNone(result["rows"][BRANCH]["unpublished"])
            self.assertIsNone(result["rows"][BRANCH]["upstreamDelta"])

    def test_offline_and_delta(self):
        old = collect()
        self.assertEqual(old["rows"][BRANCH]["cachedHead"], self.two)
        self.assertIsNone(old["counts"]["unpublished"])
        before = self.root / "cursor"
        before.write_text(encode(signed(old)))
        self.assertIsNone(delta(collect(), before))
        self.git("branch", "new-work", self.base)
        self.assertEqual(list(delta(collect(), before)["rows"]), ["new-work"])
        Path("notes").write_text("changed")
        first = collect()
        before.write_text(encode(signed(first)))
        Path("notes").write_text("another change")
        self.assertEqual(list(delta(collect(), before)["rows"]), ["main"])
        before.write_text(encode(signed(first)).replace("new-work", "fake"))
        with self.assertRaises(ValueError):
            delta(collect(), before)

    def test_pr_source_fork_separation_and_instability(self):
        repo = dict(full_name=REPO)
        pr = dict(number=30, state="open", draft=True, updated_at="2026-01-01T00:00:00Z",
                  base=dict(repo=repo, sha=self.base, ref="main"),
                  head=dict(repo=repo, ref=BRANCH, sha=self.one))
        other = dict(pr, number=31, head=dict(pr["head"], repo=dict(full_name="fork/work")))
        with patch.object(readers, "api", return_value=[pr, other]):
            rows = readers.open_prs()
            self.assertEqual(rows[BRANCH][0]["number"], 30)
            self.assertTrue(rows[":external:31"][0]["external"])
        with patch.object(readers, "origin", side_effect=[{"main": self.base}, {"main": self.two}]), \
             patch.object(readers, "open_prs", return_value=rows):
            with self.assertRaisesRegex(ValueError, "changed"):
                collect(True)

    def test_cli_full_and_empty_delta(self):
        cli = [sys.executable, "-EsB", CLI, "inventory"]
        cursor = self.root / "baseline"
        cursor.write_bytes(subprocess.check_output(cli + ["--json"]))
        self.assertEqual(subprocess.check_output(cli + ["--since", str(cursor)]), b"")
        text = subprocess.check_output(cli + ["--branch", BRANCH], text=True)
        self.assertIn(BRANCH, text)
        self.assertNotIn("legacy", text)

    def test_historical_scale_dedup(self):
        # Synthetic counterpart of b064761. 46 trees, 24 already integrated,
        # three same-name tips each ahead by one and 52 distinct unpublished commits.
        tips = {"main": self.base}
        local = [self.base] * 24
        self.git("switch", "-qc", "sample")
        for line in range(22):
            tip = self.git("rev-parse", "HEAD")
            if line < 3:
                tips[f"old-{line}"] = tip
            for n in range(1 if line < 3 else (3 if line < 14 else 2)):
                tip = self.commit(f"{line}-{n}")
            local.append(tip)
            self.git("switch", "-qc", f"group-{line}", self.base)
        union = missing(set(local), tips)
        self.assertEqual((len(local), local.count(self.base), len(union)), (46, 24, 52))
        self.assertEqual([len(unique(oid, union)) for oid in local[24:27]], [1, 1, 1])
