import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from flow.brief import guide, render
from flow.risk import assess, classify
from lifecycle import no_overlap

ROOT = Path(__file__).resolve().parents[2]
CLI = str(Path(__file__).with_name("lifecycle.py"))


def row(i, paths):
    return dict(issue=i, branch=f"feature/{i}-worker", owner="worker", status="active",
                scope=paths, base="a"*40, depends=[], goal="最小交付", acceptance="离线检查")


class TaskView(unittest.TestCase):
    def test_no_truncation_or_overlap_regression(self):
        owner = row(12, ["core/src/One/", "tools/sub.py"])
        owner["goal"] = "证据" * 3000
        other = row(13, ["core/src/one", "ui/"])
        self.assertNotIn(owner["goal"], render([owner]))
        for path in ["CORE/src/one", "core/src/one/a.rs", "tools/", "tools/sub.py"]:
            self.assertIn(owner["goal"], render([owner], scopes=[path]))
            with self.assertRaises(SystemExit):
                no_overlap(row(14, [path]), [owner])
        for path in ("./core/src/one/file", "core/src", "CORE/src/ONE", "."):
            self.assertIn(owner["goal"], render([owner], scopes=[path]))
            self.assertIn("BACKEND-PLAN", guide("auto", [path]))
        self.assertIn(owner["goal"], render([owner, other]))
        self.assertIn(owner["goal"], render([owner], issue=12))
        self.assertNotIn(owner["goal"], render([owner], scopes=["core/src/oneX/"]))

    def test_recorded_sample(self):
        from flow.benchmark import measure
        report = measure()
        self.assertEqual((report["records"], report["original_chars"]), (19, 35604))
        self.assertLessEqual(report["brief_chars"], 5500)
        self.assertLessEqual(report["guide_chars"], 5000)
        self.assertEqual(report["actual"], dict(full_jobs=12, runner_seconds=3364, busy_seconds=2398))
        self.assertEqual(report["simulated_best_case"]["full_jobs"], 9)
        self.assertEqual(report["wait_seconds"], 2451)

    def test_ordinary_budget_and_escalation(self):
        rows = [row(i, [f"docs/{i}.md"]) for i in range(1, 20)]
        self.assertLessEqual(len(render(rows)), 5500)
        normal = guide("auto", ["docs/guide.md"])
        self.assertLessEqual(len((ROOT/"AGENTS.md").read_text()) + len(normal), 5000)
        self.assertIn("ISSUES.md", normal)
        self.assertIn("BACKEND-PLAN", guide("auto", ["core/src/one/"]))
        self.assertIn("保护规则", guide("auto", ["tools/git_guard/guard.py"]))
        self.assertIn("RELEASE", guide("auto", []))

    def test_advisory_levels(self):
        cases = [
            ("L0", {"docs/recipe.md": "example"}),
            ("L1", {"core/src/chat/draft.rs": "fn store() {}"}),
            ("L3", {"core/src/coordination/domain/views.rs": 'if !actor.has("write")'}),
            ("L2", {"engineering/ARCHITECTURE.md": "架构"}),
            ("L2", {"core/src/chat/draft.rs": "pub const SIZE: usize = 1;"}),
            ("L2", {"core/src/chat/local.rs": "old", "ui/entry.js": "new"}),
            ("L2", {"contracts/src/lib.rs": "enum Stage {}"}),
            ("L3", {"docs/r.md": "a", "core/src/chat/local.rs": "self.grants.remove(&k)"}),
            ("L3", {"core/src/chat/local.rs": "release_writer()"}),
            ("L3", {"tools/git_guard/guard.py": "print()"}),
            ("L3", {"migrations/001.sql": "alter"}),
            ("L3", {"alien/thing": "something"}),
            ("L3", {"ui/a.js": None}), ("L3", {})]
        for level, paths in cases:
            with self.subTest(paths=paths):
                self.assertEqual(classify(paths)["level"], level)


class BranchFixture(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        before = Path.cwd()
        self.addCleanup(os.chdir, before)
        os.chdir(self.temp.name)
        old = dict(os.environ)
        self.addCleanup(lambda: (os.environ.clear(), os.environ.update(old)))
        for k in list(os.environ):
            if k.startswith("GIT_"):
                del os.environ[k]
        os.environ.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        self.commit("README.md", "initial")
        self.task = row(500, ["core/src/widget/"])
        self.task["base"] = self.git("rev-parse", "HEAD")
        self.git("switch", "-qc", self.task["branch"])
        self.commit("engineering/tasks/" + self.task["branch"] + ".json",
                    json.dumps(self.task, ensure_ascii=False))
        self.commit("core/src/widget/local.rs", "fn demo() {}")

    def git(self, *args):
        return subprocess.check_output(["git", *args], text=True).strip()

    def commit(self, path, content):
        path = Path(path)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)
        self.git("add", "--", str(path))
        self.git("commit", "-qm", "test: fixture")

    def test_jsonl_and_cli(self):
        def cli(*args):
            return subprocess.check_output([sys.executable, "-EsB", CLI, "list", *args], text=True)
        self.assertEqual(cli(), json.dumps(self.task, ensure_ascii=False) + "\n")
        self.assertIn("#500 active", cli("--brief"))
        self.assertIn("最小交付", cli("--brief", "--scope", "core/src/widget/local.rs"))
        self.assertIn("最小交付", cli("--issue", "500"))

    def test_enclosing_declaration_changes_level(self):
        for template, old, new, level in [
                ("impl DenyAllAccess {\n fn writable(&self) -> bool {\n %s\n }\n}", "false", "true", "L3"),
                ("pub trait Clock {\n fn now(&self) -> %s;\n}", "i32", "i64", "L2"),
                ("fn local() -> bool {\n %s\n}", "true", "false", "L1")]:
            self.commit("core/src/widget/local.rs", template % old)
            base = self.git("rev-parse", "HEAD")
            self.commit("core/src/widget/local.rs", template % new)
            self.assertEqual(assess(base, self.git("rev-parse", "HEAD"))["level"], level)

    def test_same_patch_changed_upstream(self):
        for path, code, severity in [
                ("docs/a.md", "note", "L1"),
                ("contracts/src/lib.rs", "pub fn new_api() {}", "L2"),
                ("core/src/widget/auth.rs", "grant.revoke()", "L3")]:
            old = self.git("rev-parse", "HEAD")
            self.git("switch", "-q", "main")
            self.commit(path, code)
            base = self.git("rev-parse", "HEAD")
            self.git("switch", "-q", self.task["branch"])
            self.git("merge", "-q", "--no-edit", "main")
            head = self.git("rev-parse", "HEAD")
            report = assess(base, head, old)
            self.assertEqual(report["level"], severity)
            self.assertTrue(report["sync"]["patch_equal"])
            self.assertIn(path, report["sync"]["paths"])
            self.assertTrue(report["sync"]["revalidate"])

    def test_delete_and_rename(self):
        self.commit("core/src/widget/auth.rs", "fn check() {}")
        self.git("branch", "-f", "main", "HEAD")
        self.git("mv", "core/src/widget/auth.rs", "core/src/widget/renamed.rs")
        self.git("commit", "-qm", "test: move")
        result = assess(self.git("rev-parse", "main"), self.git("rev-parse", "HEAD"))
        self.assertEqual(result["level"], "L3")
        self.assertIn("core/src/widget/auth.rs", result["paths"])

    def test_mode_in_content_is_not_a_file_mode_change(self):
        path = "docs/guide.md"
        base = self.git("rev-parse", "HEAD")
        self.commit(path, "Read mode and edit mode are different.\n")
        head = self.git("rev-parse", "HEAD")
        self.assertEqual(assess(base, head)["level"], "L0")
        self.git("update-index", "--chmod=+x", path)
        self.git("commit", "-qm", "test: executable")
        self.assertEqual(assess(head, self.git("rev-parse", "HEAD"))["level"], "L3")
