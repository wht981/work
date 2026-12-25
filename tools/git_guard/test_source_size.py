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
        for path in ("core/tests/restart.rs", "tools/git_guard/test_foo.py",
                     "contracts/api.test.cjs", "ui/check.cjs"):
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
        self.assertFalse(size.violations({}, {"core/tests/one.rs": 900, "core/migrations/x.sql": 900}))

    def test_real_registration_overrides_test_names(self):
        for name in ("send_test", "send_spec", "tests"):
            path = f"core/src/chat/{name}.rs"
            files = {"core/src/chat/mod.rs": f"mod {name};", path: "z\n" * 830}
            self.assertTrue(size.violations({}, size.measure(files)))
        for name in ("ui/view.test.js", "ui/view.spec.ts", "ui/tests/view.js"):
            self.assertTrue(size.violations({}, {name: 850}))

    def test_test_declaration_and_nested_files(self):
        files = {"core/src/lib.rs": "#[cfg(test)] mod boundary; mod api;",
                 "core/src/boundary.rs": "mod sub;", "core/src/boundary/sub.rs": "",
                 "core/src/api.rs": '#[cfg(test)] mod tests;',
                 "core/src/api/tests.rs": '#[path = "bridge.rs"] mod bridge;',
                 "core/src/api/bridge.rs": "", "core/src/api/tests/unrelated.rs": ""}
        labels = size.classify(files)
        for name in ("boundary.rs", "boundary/sub.rs", "api/tests.rs", "api/bridge.rs"):
            self.assertEqual(labels["core/src/" + name], "测试")
        self.assertEqual(labels["core/src/api/tests/unrelated.rs"], "实现")
        files["core/src/boundary.rs"] += "\n#[test]\nfn it_works() {}"
        self.assertEqual(size.measure(files)["core/src/boundary.rs"], 3)
        files["core/src/lib.rs"] += '\n#[path = "boundary.rs"] mod live;'
        self.assertEqual(size.classify(files)["core/src/boundary.rs"], "实现")

    def test_inline_module_paths_and_cfg_inheritance(self):
        path = "core/src/data/body.rs"
        root = "core/src/lib.rs"
        alias = '#[cfg(test)] #[path = "data/body.rs"] mod test_only;'
        for code, expected in (
                (alias + " pub mod data { pub mod body; }", "实现"),
                (alias + ' mod data { #[path = "body.rs"] mod alt; }', "实现"),
                (alias + ' mod data { fn f() { if true {} } mod body; }', "实现"),
                ("#[cfg(test)] mod data { mod body; }", "测试"),
                ('#[path = "data/body.rs"] #[cfg(test)] mod alt;', "测试"),
                ('#[cfg(test)] mod data { mod unrelated {} mod body; }', "测试"),
                ('#[cfg(test)] mod helper {} pub mod data { mod body; }', "实现")):
            with self.subTest(code=code):
                files = {root: code, path: "// 851\n" * 851}
                labels = size.classify(files)
                self.assertEqual(labels[path], expected)
                self.assertEqual(bool(size.violations({}, size.measure(files), labels)), expected == "实现")
        files = {"core/src/outer.rs": "mod data { mod inner { mod body; } }",
                 "core/src/lib.rs": '#[cfg(test)] #[path = "outer/data/inner/body.rs"] mod t; mod outer;',
                 "core/src/outer/data/inner/body.rs": "pub fn x() {}"}
        self.assertEqual(size.classify(files)["core/src/outer/data/inner/body.rs"], "实现")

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
                git("add", "--", str(path))
                rust = Path("core/src")
                rust.mkdir(parents=True)
                (rust / "lib.rs").write_text("#[cfg(test)] mod boundary;")
                (rust / "boundary.rs").write_text("// long\n" * 851)
                git("add", "--", "core")
                size.check("HEAD", "")
                git("-c", "user.name=Test", "-c", "user.email=a@example.invalid", "commit", "-qm", "tests")
                (rust / "lib.rs").write_text("mod boundary;")
                with self.assertRaisesRegex(SystemExit, "851 > 800"):
                    size.check("HEAD", None)
                (rust / "lib.rs").write_text("#[cfg(test)] mod boundary;")
                path.unlink()
                path.symlink_to("missing")
                with self.assertRaises(SystemExit):
                    size.check("HEAD", None)
            finally:
                os.chdir(previous)
