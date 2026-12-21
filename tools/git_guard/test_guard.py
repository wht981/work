"""Exercise the real Git hooks on disposable repositories, never on the developer's refs."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

GUARD = str(Path(__file__).resolve().with_name("guard.py"))


class GitPolicy(unittest.TestCase):
    def run_cmd(self, *args, error=None):
        result = subprocess.run(args, cwd=self.repo, env=self.env, text=True,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if error is None:
            self.assertEqual(result.returncode, 0, result.stdout)
        else:
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn(error, result.stdout)
        return result.stdout.strip()

    def git(self, *args, **kwargs):
        return self.run_cmd("git", *args, **kwargs)

    def guard(self, *args, **kwargs):
        return self.run_cmd(sys.executable, GUARD, *args, **kwargs)

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.repo = Path(temp.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        self.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "Local test")
        self.git("config", "user.email", "test@example.invalid")
        self.git("commit", "--allow-empty", "-qm", "chore: fixture")
        self.git("init", "--bare", "-q", "sink.git")
        self.git("remote", "add", "origin", str(self.repo / "sink.git"))
        self.git("push", "-q", "origin", "main")
        self.guard("install")
        self.guard("doctor")

    def stage(self, path, contents="sample\n"):
        target = self.repo / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(contents)
        self.git("add", "--", path)

    def test_main_and_detached(self):
        self.git("commit", "--allow-empty", "-m", "chore: forbidden", error="禁止在 main")
        self.git("switch", "--detach")
        self.git("commit", "--allow-empty", "-m", "chore: detached", error="detached HEAD")
        self.git("switch", "-c", "p0/wrong")
        self.git("commit", "--allow-empty", "-m", "chore: spelling", error="禁止在 p0/wrong")

    def test_scope_and_rename(self):
        self.git("switch", "-c", "p0/a-desktop")
        self.stage("engineering/p0/B/foo")
        self.git("commit", "-m", "test: wrong path", error="越界")
        self.git("switch", "-c", "p0/b-records")
        self.git("commit", "-m", "test: own path")
        self.git("switch", "-c", "p0/d-experience")
        (self.repo / "engineering/p0/D").mkdir()
        self.git("mv", "engineering/p0/B/foo", "engineering/p0/D/bar")
        self.git("commit", "-m", "test: rename", error="越界")

    def test_secret_and_subject(self):
        self.git("switch", "-c", "feature/test")
        self.stage("note", "ghp_" + "x" * 40)
        self.git("commit", "-m", "feat: bad", error="令牌")
        self.stage("note")
        self.git("commit", "-m", "wip", error="提交标题")
        self.git("commit", "-m", "feat(ui): 有效标题")
        self.stage(".env.local")
        self.git("commit", "-m", "chore: config", error="敏感文件")

    def test_push_and_refs(self):
        self.git("switch", "-c", "p0/f-validation")
        self.stage("engineering/p0/F/spec.json", "{}\n")
        self.git("commit", "-m", "test: first")
        self.git("push", "origin", "HEAD:main", error="禁止直接推送")
        self.git("push", "origin", "HEAD:p0/f-validation", error="HANDOFF")
        self.stage("engineering/p0/F/HANDOFF.md")
        self.git("commit", "-m", "docs: handoff")
        self.git("push", "origin", "HEAD:p0/f-validation")
        self.git("push", "origin", ":p0/f-validation", error="删除操作")
        self.git("update-ref", "refs/heads/main", "HEAD", error="只允许快进")
        self.git("update-ref", "-d", "refs/heads/main", error="禁止删除")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        self.git("switch", "main")
        self.git("merge", "--ff-only", "origin/main")

    def test_ci_checks_history_and_module_ownership(self):
        self.git("switch", "-c", "chore/test")
        self.stage("core/model.py")
        self.git("commit", "-m", "feat: data")
        self.git("rm", "core/model.py")
        self.git("commit", "-m", "revert: remove data")
        self.guard("range", "feature/return-to-reading", "main", "HEAD", error="越界")
        self.guard("range", "feature/evidence-and-decisions", "main", "HEAD")

    def test_general_branch_cannot_write_shared_files(self):
        self.git("switch", "-c", "fix/test")
        self.stage("package.json")
        self.git("commit", "-m", "fix: deps", error="公共配置")


if __name__ == "__main__":
    unittest.main(verbosity=2)
