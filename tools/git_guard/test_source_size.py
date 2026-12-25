"""Source size must follow the exact candidate snapshot, never another worktree."""
from pathlib import Path
import os
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import source_size as size


class SourceSize(unittest.TestCase):
    def test_separate_counts(self):
        for path in ("core/src/chat/mod.rs", "ui/Inbox.tsx", "ui/layout.css", "app/main.cjs",
                     "tools/git_guard/guard.py", "new/lib.js", "core/src/testimony.rs"):
            self.assertIn(size.group(path), ("实现", "工具"))
        for path in ("core/src/chat/tests.rs", "core/tests/restart.rs", "tools/test_foo.py",
                     "ui/a.test.tsx", "ui/check.cjs", "core/src/chat/scenario_tests.rs"):
            self.assertEqual(size.group(path), "测试")
        self.assertEqual(size.group("contracts/desktop.d.ts"), "生成")
        self.assertEqual(size.group("contracts/other.d.ts"), "实现")
        self.assertEqual(size.group("core/migrations/004.sql"), "迁移")
        self.assertEqual(size.group("tools/api-fixtures/events/model.py"), "样例")
        self.assertEqual(size.group("engineering/p0/D/script.js"), "原型")
        self.assertIsNone(size.group("README.md"))

    def test_boundaries_and_debt(self):
        path = "core/src/demo.rs"
        for old, new in [(0, 500), (0, 501), (0, 800), (801, 801), (850, 820)]:
            self.assertFalse(size.violations({path: old}, {path: new}))
        for old, new in [(0, 801), (800, 801), (801, 802)]:
            self.assertTrue(size.violations({path: old}, {path: new}))
        self.assertTrue(size.violations({path: 900}, {"ui/x.ts": 900}))
        self.assertTrue(size.violations({}, {"tools/guard.py": 801}))
        self.assertFalse(size.violations({}, {"core/src/tests.rs": 900, "core/migrations/x.sql": 900}))

    def test_inline_tests(self):
        src = 'fn run() {}\n#[cfg(test)]\nmod tests {\n}\nfn after() {}\n'
        self.assertEqual(size.measure({"app/main.rs": src, "ui/x.js": src}),
                         {"app/main.rs": 2, "ui/x.js": 5})

    @patch.dict(os.environ, {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"})
    def test_git_snapshots(self):
        for key in list(os.environ):
            if key.startswith("GIT_") and not key.startswith("GIT_CONFIG_"):
                del os.environ[key]
        previous = os.getcwd()
        with tempfile.TemporaryDirectory() as repo:
            try:
                os.chdir(repo)
                def git(*args):
                    subprocess.run(["git", *args], check=True, capture_output=True)
                git("init", "-q")
                path = Path("with spaces.js")
                path.write_text("a\n" * 801)
                git("add", "--", str(path))
                git("-c", "user.name=Test", "-c", "user.email=a@example.invalid", "commit", "-qm", "base")
                path.write_text("a\n" * 802)
                git("add", "--", str(path))
                path.write_text("a\n")
                size.check("HEAD", None)
                with self.assertRaisesRegex(SystemExit, "802"):
                    size.check("HEAD", "")
                size.check("HEAD", "HEAD")
                path.unlink()
                path.symlink_to("missing")
                with self.assertRaises(SystemExit):
                    size.check("HEAD", None)
            finally:
                os.chdir(previous)
