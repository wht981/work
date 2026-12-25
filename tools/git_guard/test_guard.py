"""Exercise the real Git hooks on disposable repositories, never on the developer's refs."""
import os
from pathlib import Path
import subprocess
import shutil
import sys
import tempfile
import unittest

from sync import DOCS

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

    def task(self, *scopes, ready=True, **kwargs):
        args = ["start", "--offline", "--owner", "dev", "--goal", "fixture", "--acceptance", "tests"]
        for scope in scopes:
            args.extend(["--scope", scope])
        tool = str(Path(GUARD).with_name("lifecycle.py"))
        self.run_cmd(sys.executable, tool, *args, **kwargs)
        if "error" in kwargs:
            return
        if ready:
            self.run_cmd(sys.executable, tool, "finish", "--evidence", "tested",
                         "--risks", "none", "--next", "review")
        self.git("add", "--", "engineering/tasks")

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.repo = Path(temp.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        self.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "Local test")
        self.git("config", "user.email", "test@example.invalid")
        source = Path(GUARD).parents[2]
        for name in DOCS:
            target = self.repo / name
            target.parent.mkdir(exist_ok=True, parents=True)
            target.write_text("Initial " + name)
        for name in ("git_guard", "quiet"):
            shutil.copytree(source / "tools" / name, self.repo / "tools" / name,
                            ignore=shutil.ignore_patterns("__pycache__"))
        self.git("add", "--", "tools", "engineering", "AGENTS.md")
        self.git("commit", "-qm", "chore: fixture")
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

    def publish_policy_change(self, path="AGENTS.md", content="Current policy"):
        self.git("clone", "-q", "-b", "main", "sink.git", "upstream")
        (self.repo / "upstream" / path).write_text(content)
        self.git("-C", "upstream", "add", "--", path)
        self.git("-C", "upstream", "-c", "user.name=maintainer", "-c",
                 "user.email=test@example.invalid", "commit", "-qm", "docs: update policy")
        self.git("-C", "upstream", "push", "-q", "origin", "main")
        return self.git("-C", "upstream", "rev-parse", "HEAD")

    def test_linked_worktree_uses_main_without_touching_files(self):
        self.git("worktree", "add", "-q", "-b", "feature/942-sync", "other worktree", "main")
        child = self.repo / "other worktree"
        def other(*args, **kwargs):
            return self.git("-C", str(child), *args, **kwargs)
        old = other("rev-parse", "HEAD")
        (child / "AGENTS.md").write_text("different")
        other("add", "AGENTS.md")
        (child / "AGENTS.md").write_text("unfinished")
        (child / "tools/git_guard/issues.py").write_text("raise SystemExit(99)")
        (child / "private.txt").write_text("local")
        before = other("status", "--porcelain")
        new = self.publish_policy_change()
        self.assertIn("Current policy", other("work", "sync"))
        self.assertEqual(other("rev-parse", "HEAD"), old)
        self.assertEqual(other("status", "--porcelain"), before)
        self.assertEqual((child / "AGENTS.md").read_text(), "unfinished")
        self.assertEqual(other("show", ":AGENTS.md"), "different")
        self.assertEqual((child / "private.txt").read_text(), "local")
        self.assertIn(new, self.git("work", "doctor"))
        self.assertEqual(Path(other("work", "root")).name, new)
        self.assertIn("usage", other("work", "issues", "--help"))
        self.assertIn("usage", other("work", "quiet", "--help"))
        self.assertIn("usage", other("work", "ego", "--help"))
        self.assertIn("后端静态检查通过", other("work", "backend"))
        import json
        output = json.loads(other("work", "prompt"))["hookSpecificOutput"]
        self.assertEqual(output["hookEventName"], "UserPromptSubmit")
        self.assertIn("Current policy", output["additionalContext"])
        other("work", "guard", "install", error="仅从")
        self.run_cmd(sys.executable, GUARD, "install", error="已同步")

    def test_offline_changed_origin_and_rollback(self):
        old = self.git("rev-parse", "main")
        new = self.publish_policy_change()
        self.git("work", "sync")
        self.assertIn("离线", self.git("work", "sync", "--offline"))
        (self.repo / "sink.git").rename(self.repo / "unavailable.git")
        self.assertIn("离线", self.git("work", "sync"))
        self.assertIn(new, self.git("work", "doctor"))
        (self.repo / "unavailable.git").rename(self.repo / "sink.git")
        self.git("remote", "set-url", "origin", "another.git")
        self.git("work", "sync", error="origin 地址")
        self.git("remote", "set-url", "origin", str(self.repo / "sink.git"))
        self.git("-C", "sink.git", "update-ref", "refs/heads/main", old)
        self.git("work", "sync", error="拒绝降级")
        self.assertEqual(new, os.readlink(self.repo / ".git/work-policy/current"))
        self.assertEqual(new, self.git("rev-parse", "origin/main"))
        self.assertIn("同步失败", self.git("work", "prompt"))

    def prompt(self, *prefix):
        import json
        data = json.loads(self.git(*prefix, "work", "prompt"))["hookSpecificOutput"]
        self.assertEqual(data["hookEventName"], "UserPromptSubmit")
        return data["additionalContext"]

    def slow_remote(self):
        # A closed gate keeps the real fetch pending until all prompts return.
        wrapper = self.repo / "upload"
        wrapper.write_text("""#!/bin/sh
cd "$(dirname "$0")" || exit 1
echo fetch >> calls
i=0
while ! test -f release && test "$i" -lt 150; do
    sleep 0.05
    i=$((i+1))
done
exec git-upload-pack "$@"
""")
        wrapper.chmod(0o755)
        self.git("config", "remote.origin.uploadpack", str(wrapper))

    def wait_refresh(self):
        import time
        import fcntl
        store = self.repo / ".git/work-policy"
        for _ in range(200):
            if (store / "refresh.json").exists():
                with (store / "fetch.lock").open() as lock:
                    try:
                        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        return
                    except BlockingIOError:
                        pass
            time.sleep(.05)
        self.fail("background refresh did not finish")

    def test_six_concurrent_prompts_share_update(self):
        from concurrent.futures import ThreadPoolExecutor
        trees = [f"session-{i}" for i in range(6)]
        for tree in trees:
            self.git("worktree", "add", "-q", "--detach", tree, "main")
            (self.repo / tree / "AGENTS.md").write_text(tree)
        new = self.publish_policy_change()
        self.slow_remote()
        try:
            with ThreadPoolExecutor(max_workers=6) as pool:
                outputs = list(pool.map(lambda tree: self.prompt("-C", tree), trees))
            for tree, context in zip(trees, outputs):
                self.assertTrue(context.endswith("Initial AGENTS.md"), context)
                self.assertEqual((self.repo / tree / "AGENTS.md").read_text(), tree)
        finally:
            (self.repo / "release").touch()
        self.wait_refresh()
        self.assertIn(new, self.git("work", "doctor"))
        self.assertTrue(self.prompt().endswith("Current policy"))
        self.assertEqual((self.repo / "calls").read_text().splitlines(), ["fetch"])
        self.git("work", "sync", "--require-online")
        self.assertEqual(len((self.repo / "calls").read_text().splitlines()), 2)

    def test_offline_backoff_and_force(self):
        import json
        from sync import due
        store = self.repo / ".git/work-policy"
        state = store / "refresh.json"
        (self.repo / "sink.git").rename(self.repo / "unavailable.git")
        self.assertTrue(self.prompt().endswith("Initial AGENTS.md"))
        self.wait_refresh()
        for i, delay in enumerate((60, 300, 900, 1800, 1800)):
            if i:
                self.git("work", "sync", "--require-online", error="离线")
            data = json.loads(state.read_text())
            self.assertFalse(due(data, data["time"] + delay - 1))
            self.assertTrue(due(data, data["time"] + delay))
            self.assertTrue(due(data, data["time"] - 1))
            self.assertIn("离线", self.prompt())
            self.assertEqual(data, json.loads(state.read_text()))
        self.guard("pre-push", error="离线")
        (self.repo / "unavailable.git").rename(self.repo / "sink.git")
        self.git("work", "sync", "--require-online")
        data = json.loads(state.read_text())
        self.assertEqual(data["failures"], 0)
        self.assertFalse(due(data, data["time"] + 899))
        self.assertTrue(due(data, data["time"] + 900))
        self.assertNotIn("离线", self.prompt())

    def test_prompt_local_fast_forward_and_integrity(self):
        self.git("work", "sync")
        new = self.publish_policy_change()
        self.git("fetch", "origin", "main")
        self.git("merge", "--ff-only", "origin/main")
        self.assertIn(new, self.prompt())
        self.wait_refresh()
        self.git("work", "sync")
        root = Path(self.git("work", "root"))
        (root / "AGENTS.md").write_text("tampered")
        self.assertIn("同步失败", self.prompt())

    def test_expired_cache_rollback_and_recovery(self):
        import json
        old = self.git("rev-parse", "main")
        new = self.publish_policy_change()
        self.git("work", "sync")
        state = self.repo / ".git/work-policy/refresh.json"
        self.git("-C", "sink.git", "update-ref", "refs/heads/main", old)
        state.write_text("{broken")
        self.assertTrue(self.prompt().endswith("Current policy"))
        # The worker records the rejected observation without changing the
        # active version. A later online recovery can replace that observation.
        import time
        for _ in range(200):
            if self.git("rev-parse", "refs/work/observed-main") == old:
                break
            time.sleep(.05)
        self.assertIn("同步失败", self.prompt())
        self.assertEqual(self.git("rev-parse", "origin/main"), new)
        self.git("-C", "sink.git", "update-ref", "refs/heads/main", new)
        self.git("work", "sync", "--require-online")
        data = json.loads(state.read_text())
        self.assertEqual(data["sha"], new)
        self.assertTrue(self.prompt().endswith("Current policy"))

    def test_legacy_installer_refuses_new_path(self):
        target = self.git("config", "--get", "core.hooksPath")
        # Old guard.py installs only when the path is empty or exactly work-hooks.
        self.assertNotIn(target, ("", str(self.repo.resolve() / ".git/work-hooks")))
        self.assertEqual(target, str(self.repo.resolve() / ".git/work-policy/hooks"))
        self.git("work", "doctor")

    def test_incomplete_update_keeps_old_hooks(self):
        old = self.git("rev-parse", "main")
        self.git("clone", "-q", "-b", "main", "sink.git", "upstream")
        self.git("-C", "upstream", "rm", "tools/git_guard/quiet.py")
        self.git("-C", "upstream", "-c", "user.name=maintainer", "-c",
                 "user.email=test@example.invalid", "commit", "-qm", "test: incomplete")
        self.git("-C", "upstream", "push", "-q", "origin", "main")
        self.git("work", "sync", error="不完整")
        self.assertEqual(self.git("rev-parse", "origin/main"), old)
        self.assertEqual(os.readlink(self.repo / ".git/work-policy/current"), old)
        self.assertIn(old, self.git("work", "doctor"))

    def test_actual_hook_updates_without_switching_task(self):
        self.git("switch", "-c", "feature/942-sync")
        self.task("ui/")
        self.stage("ui/view")
        quiet = (self.repo / "tools/git_guard/quiet.py").read_text()
        self.publish_policy_change("tools/git_guard/quiet.py",
                                   quiet + "\nraise SystemExit('updated fixture gate')\n")
        self.git("work", "sync")
        self.git("commit", "-m", "feat: view", error="updated fixture gate")

    def test_snapshot_integrity_and_old_branch_install(self):
        root = Path(self.git("work", "root"))
        (root / "engineering/GIT.md").write_text("tampered")
        self.git("work", "doctor", error="内容不符")
        self.git("work", "sync", "--offline", error="内容不符")
        self.git("switch", "-c", "feature/942-old")
        self.guard("install", error="仅允许")

    def test_quiet_hook_checks_index_before_worktree(self):
        self.git("switch", "-c", "feature/942-quiet")
        self.task("ui/")
        import json
        cases = json.loads(Path(GUARD).with_name("quiet-cases.json").read_text())
        path, bad = next(case for case in cases["blocked"] if case[0].startswith("ui/"))
        self.stage(path, bad)
        (self.repo / path).write_text("safe")
        self.git("commit", "-m", "test: visible", error="Work Quiet")
        self.stage(path, "safe")
        (self.repo / path).write_text(bad)
        self.git("commit", "-m", "test: hidden")
        self.guard("range", "feature/942-quiet", "main", "HEAD")

    def test_main_and_detached(self):
        self.git("commit", "--allow-empty", "-m", "chore: forbidden", error="禁止在 main")
        self.git("switch", "--detach")
        self.git("commit", "--allow-empty", "-m", "chore: detached", error="detached HEAD")
        self.git("switch", "-c", "p0/wrong")
        self.git("commit", "--allow-empty", "-m", "chore: spelling", error="禁止在 p0/wrong")

    def test_api_index_range_and_peers(self):
        import json
        from test_api_domains import declaration
        from api_domains import BRANCHES, ROOT
        branch = next(b for b, d in BRANCHES.items() if d == "chat")
        self.git("switch", "-c", branch)
        self.task(ready=False)
        path = ROOT + "chat/contract.json"
        valid = json.dumps(declaration("chat", "execution"))
        self.stage(path, "{}")
        (self.repo / path).write_text(valid)
        self.git("commit", "-m", "docs: invalid index", error="清单结构")
        self.git("add", "--", path)
        self.git("work", "lifecycle", "finish", "--evidence", "ok", "--risks", "draft", "--next", "review")
        self.git("add", "--", "engineering/tasks")
        self.git("commit", "-qm", "docs: chat")
        (self.repo / path).write_text("{}")
        self.guard("range", branch, "main", "HEAD")
        self.git("work", "api", error="清单结构")
        (self.repo / path).write_text(valid)
        self.assertIn("待对照", self.git("work", "api", "--peers"))
        self.git("work", "api", "--complete", error="全域核对")
        peer = next(b for b, d in BRANCHES.items() if d == "execution")
        self.git("switch", "-c", peer, "main")
        self.task(ready=False)
        other = declaration("execution", "chat")
        other["exports"]["Run"]["fields"]["id"] = "integer"
        self.stage(ROOT + "execution/contract.json", json.dumps(other))
        self.git("commit", "-qm", "docs: execution")
        self.git("work", "api", "--peers", error="fields.id")
        self.git("work", "lifecycle", "finish", "--evidence", "test", "--risks", "draft",
                 "--next", "check", error="fields.id")
        self.git("switch", branch)
        self.git("work", "api", "--peers", error="fields.id")
        self.git("switch", "-c", "research/999-test", "main")
        self.task(ROOT + "chat/", error="对应工单")

    def test_backend_reads_index_and_committed_blobs(self):
        self.git("switch", "-qc", "feature/14-return-to-reading")
        self.task("ui/")
        self.stage("ui/view.ts", "fetch(url)\n")
        (self.repo / "ui/view.ts").write_text("render()\n")
        self.git("commit", "-m", "feat: renderer", error="页面只使用受控")
        self.git("add", "ui/view.ts")
        self.git("commit", "-m", "feat: renderer")
        self.guard("range", "feature/14-return-to-reading", "main", "HEAD")
        self.stage("ui/view.ts", "fetch(url)\n")
        tree = self.git("write-tree")
        bad = self.git("commit-tree", tree, "-p", "HEAD", "-m", "feat: bad\n\nRefs #14")
        self.guard("range", "feature/14-return-to-reading", "main", bad, error="页面只使用受控")

    def test_source_growth_uses_index(self):
        self.git("switch", "-c", "feature/942-size")
        self.task("ui/")
        self.stage("ui/list.ts", "// line\n" * 801)
        (self.repo / "ui/list.ts").write_text("// short\n")
        self.git("commit", "-m", "feat: long file", error="ui/list.ts 801 > 800")
        self.stage("ui/list.ts", "// line\n" * 800)
        self.stage("ui/view.test.js", "// line\n" * 850)
        self.git("commit", "-m", "feat: renamed file", error="ui/view.test.js 850 > 800")
        self.stage("ui/view.test.js", "// short\n")
        self.git("commit", "-m", "feat: bounded file")

    def test_scope_and_rename(self):
        self.git("switch", "-c", "p0/6-a-desktop")
        self.stage("engineering/p0/B/foo")
        self.git("commit", "-m", "test: wrong path", error="越界")
        self.git("switch", "-c", "p0/7-b-records")
        self.task()
        self.git("commit", "-m", "test: own path")
        self.git("switch", "-c", "p0/9-d-experience")
        (self.repo / "engineering/p0/D").mkdir()
        self.git("mv", "engineering/p0/B/foo", "engineering/p0/D/bar")
        self.git("commit", "-m", "test: rename", error="越界")

    def test_secret_and_subject(self):
        self.git("switch", "-c", "feature/942-test")
        self.task("note", ".env.local")
        self.stage("note", "ghp_" + "x" * 40)
        self.git("commit", "-m", "feat: bad", error="令牌")
        self.stage("note")
        self.git("commit", "-m", "wip", error="提交标题")
        self.git("commit", "-m", "feat(ui): 有效标题")
        self.stage(".env.local")
        self.git("commit", "-m", "chore: config", error="敏感文件")

    def test_push_and_refs(self):
        self.git("switch", "-c", "p0/11-f-validation")
        self.task()
        self.stage("engineering/p0/F/spec.json", "{}\n")
        self.git("commit", "-m", "test: first")
        self.git("push", "origin", "HEAD:main", error="禁止直接推送")
        self.git("push", "origin", "HEAD:p0/11-f-validation", error="HANDOFF")
        self.stage("engineering/p0/F/HANDOFF.md")
        self.git("commit", "-m", "docs: handoff")
        self.git("push", "origin", "HEAD:p0/11-f-validation")
        self.git("push", "origin", ":p0/11-f-validation", error="删除操作")
        self.git("update-ref", "refs/heads/main", "HEAD", error="只允许快进")
        self.git("update-ref", "-d", "refs/heads/main", error="禁止删除")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        self.git("switch", "main")
        self.git("merge", "--ff-only", "origin/main")

    def test_ci_checks_history_and_module_ownership(self):
        self.git("switch", "-c", "feature/15-evidence-and-decisions")
        self.task()
        self.stage("core/model.py")
        self.git("commit", "-m", "feat: data")
        self.git("rm", "core/model.py")
        self.git("commit", "-m", "revert: remove data")
        self.guard("range", "feature/14-return-to-reading", "main", "HEAD", error="Refs #14")
        self.guard("range", "feature/15-evidence-and-decisions", "main", "HEAD")

    def test_issue_hook_binds_all_commits(self):
        self.git("switch", "-c", "feature/no-number")
        self.git("commit", "--allow-empty", "-m", "feat: invalid", error="禁止在")
        self.git("switch", "-c", "feature/942-editor")
        self.task("ui/")
        self.stage("ui/app")
        self.git("commit", "-m", "feat: wrong", "-m", "Refs #24", error="Refs #942")
        self.git("commit", "-m", "feat: premature", "-m", "Fixes #942", error="只能引用")
        self.git("commit", "-m", "feat: correct")
        self.assertEqual(self.git("log", "-1", "--format=%B"), "feat: correct\n\nRefs #942")
        self.stage("ui/next")
        self.git("commit", "-m", "test: manual", "-m", "Refs #942")
        self.assertEqual(self.git("log", "-1", "--format=%B").count("Refs #942"), 1)
        self.guard("range", "feature/942-editor", "main", "HEAD")

    def test_parallel_task_syncs_unrelated_main_changes(self):
        self.git("switch", "-c", "feature/942-sync")
        self.task("ui/")
        self.stage("ui/app")
        self.git("commit", "-m", "feat: view")
        self.git("clone", "-b", "main", "sink.git", "upstream")
        self.git("-C", "upstream", "config", "user.name", "Integration")
        self.git("-C", "upstream", "config", "user.email", "merge@example.invalid")
        (self.repo / "upstream" / "new.txt").write_text("upstream\n")
        self.git("-C", "upstream", "add", "new.txt")
        self.git("-C", "upstream", "commit", "-m", "docs: upstream")
        self.git("-C", "upstream", "push", "origin", "main")
        self.git("fetch", "origin", "main")
        self.git("merge", "--no-edit", "origin/main")
        self.guard("range", "feature/942-sync", "origin/main", "HEAD")

    def test_task_required_and_cross_scope(self):
        self.git("switch", "-c", "feature/942-example")
        self.stage("ui/app")
        self.git("commit", "-m", "feat: no task", error="缺少")
        self.task("ui/", ready=False)
        self.git("commit", "-m", "feat: own scope")
        self.git("push", "origin", "HEAD:feature/942-example", error="finish")
        self.stage("core/other")
        self.git("commit", "-m", "fix: outside", error="任务越界")

    def test_policy_authorization_and_invalid_path(self):
        self.git("switch", "-c", "chore/942-check")
        self.task("../", error="无效范围")
        self.task("AGENTS.md")
        self.stage("AGENTS.md")
        self.git("commit", "-m", "chore: change rules", error="authorization")

    def test_dependency_outside_base(self):
        self.git("switch", "-c", "feature/942-blocked")
        self.run_cmd(sys.executable, str(Path(GUARD).with_name("lifecycle.py")), "start",
                     "--owner", "dev", "--goal", "feature", "--acceptance", "demo",
                     "--scope", "ui/", "--depends", "a"*40, error="依赖尚未进入")

    def test_general_branch_cannot_write_shared_files(self):
        self.git("switch", "-c", "fix/942-test")
        self.stage("package.json")
        self.git("commit", "-m", "fix: deps", error="公共配置")


if __name__ == "__main__":
    unittest.main(verbosity=2)
