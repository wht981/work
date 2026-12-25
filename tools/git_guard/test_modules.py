import os
from pathlib import Path
import subprocess
import tempfile
import backend
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from unittest.mock import patch

import modules as m


class Modules(unittest.TestCase):
    def setUp(self):
        self.files = {"core/src/chat/mod.rs": "", "core/src/dispatch/mod.rs": "mod store;",
                      "core/src/dispatch/store.rs": "", "core/src/lib.rs": ""}

    def test_edges(self):
        self.files["core/src/chat/mod.rs"] = '''
        use crate::dispatch::Grant;
        use crate::chat::store;
        // use crate::dispatch::store;
        /* use crate::dispatch::store; */
        fn x() { let s = r#"crate::dispatch::store::x()"#; }
        '''
        self.assertEqual(m.dependencies(self.files)["chat"], {"dispatch"})
        for source in ["use crate::dispatch::store::Grant;", "super::dispatch::store::read()",
                       "use crate::{dispatch::{Grant, store::X}};", "use crate::dispatch::store as s;"]:
            self.files["core/src/chat/mod.rs"] = source
            with self.subTest(source=source), self.assertRaisesRegex(SystemExit, "私有"):
                m.dependencies(self.files)

    def test_cycle(self):
        self.files["core/src/chat/mod.rs"] = "use crate::dispatch::Grant;"
        self.files["core/src/dispatch/mod.rs"] = "use crate::chat::Message;"
        with self.assertRaisesRegex(SystemExit, "循环"):
            m.dependencies(self.files)

    def test_budget(self):
        path = "core/src/chat/actions.rs"
        before = "let a = 1;\n" * 805
        self.assertEqual(m.overruns({path: before}, {path: 805}), [])
        for name, text in ((path, before + "x"), (path + ".rs", before)):
            self.assertTrue(m.overruns({name: text}, {path: 805}))
        with self.assertRaisesRegex(SystemExit, "基线"):
            m.budget_change({path: 805}, {path: 806})
        with self.assertRaisesRegex(SystemExit, "基线"):
            m.budget_change({}, {path: 805})
        m.budget_change({path: 805}, {})
        self.assertTrue(m.overruns({"core/src/chat/tests.rs": before}, {}))
        self.assertFalse(m.overruns({"core/src/chat/mod.rs": "#[cfg(test)] mod tests;",
                                     "core/src/chat/tests.rs": before}, {}))
        self.assertEqual(m.size("#[cfg(test)]\nmod tests {\n" + before + "}\nfn live() {}"), 1)
        self.assertTrue(m.long_functions("fn long() {\n" + before + "}"))

    def test_context(self):
        index = m.catalog()
        for query, name in [("修改审批重放判断", "codex"), ("进程空闲回收", "pool"),
                            ("Git 预览", "materials"), ("八域接线", "compose"),
                            ("core/src/compose/ports.rs", "compose"), ("core/src/chat/mod.rs", "chat")]:
            self.assertEqual(m.select(index, query), [name])
        with self.assertRaisesRegex(SystemExit, "未找到"):
            m.select(index, "安装电池")
        with self.assertRaisesRegex(SystemExit, "未找到"):
            m.select(index, "core/src/chat/../dispatch/mod.rs")

    def test_index(self):
        index = m.catalog()
        entry = {"x": dict(index["chat"], root="a/", read=["a/x.rs#foo"], peers=[])}
        m.validate(entry, {"a/x.rs": "fn foo() {}"})
        for text in ["// fn foo() {}", "fn foobar() {}"]:
            with self.assertRaisesRegex(SystemExit, "索引"):
                m.validate(entry, {"a/x.rs": text})
        with self.assertRaisesRegex(SystemExit, "索引"):
            m.validate(entry, {"a/y.rs": ""})
        with self.assertRaisesRegex(SystemExit, "重复"):
            m.catalog('{"a":1,"a":2}')

    def test_isolated_git_snapshots(self):
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        with patch.dict(os.environ, env, clear=True), tempfile.TemporaryDirectory() as tmp:
            old = Path.cwd()
            try:
                os.chdir(tmp)
                subprocess.run(["git", "init", "-q"], check=True)
                for path, code in self.files.items():
                    Path(path).parent.mkdir(parents=True, exist_ok=True)
                    Path(path).write_text(code)
                path = Path("core/src/chat/mod.rs")
                path.write_text("use crate::dispatch::store;")
                subprocess.run(["git", "add", "core"], check=True)
                tree = subprocess.check_output(["git", "write-tree"], text=True).strip()
                path.write_text("use crate::dispatch::Grant;")
                m.audit(backend.sources())
                for ref in ("", tree):
                    with self.assertRaisesRegex(SystemExit, "私有"):
                        m.audit(backend.sources(ref))
            finally:
                os.chdir(old)

    def test_budget_warn_then_enforce(self):
        files = {"core/src/chat/large.rs": "x\n" * 801}
        out = StringIO()
        with redirect_stderr(out):
            m.audit(files)
        self.assertIn("801 > 800", out.getvalue())
        with self.assertRaisesRegex(SystemExit, "规模超限"):
            m.audit(files, strict=True)

    def test_read_only_cli(self):
        files = {"contracts/src/lib.rs": "struct Route; struct Lease;",
                 "contracts/src/api/mod.rs": "fn negotiate() {}",
                 "adapters/codex/src/lib.rs": "",
                 "adapters/codex/src/session.rs": "fn answer_approval() {}",
                 "adapters/codex/src/wire.rs":
                     "\nfn resolved_replay_and_same_process_reconnection_are_fenced() {}"}
        files["core/src/project/mod.rs"] = "// other domain is under repair"
        out = StringIO()
        with redirect_stdout(out):
            m.navigate(files, ["context", "审批重放"])
        self.assertIn("wire.rs:2", out.getvalue())
        self.assertNotIn("pool.rs", out.getvalue())
        with self.assertRaisesRegex(SystemExit, "未找到"):
            m.navigate(files, ["context", "core/src/chat/nonexistent.rs"])
        with self.assertRaisesRegex(SystemExit, "索引"):
            m.audit({**files, m.MAP: "{}"})

    def test_private_child_and_relative_paths(self):
        self.files["core/src/dispatch/mod.rs"] = "mod ledger;"
        self.files["core/src/chat/send.rs"] = "use super::super::dispatch::ledger::State;"
        with self.assertRaisesRegex(SystemExit, "私有"):
            m.dependencies(self.files)

    def test_verified_snapshot_navigation(self):
        from test_guard import GitPolicy
        fixture = GitPolicy()
        self.addCleanup(fixture.doCleanups)
        fixture.setUp()
        # Use the same isolated main snapshot and git-work alias as a new chat.
        fixture.git("work", "sync")
        (fixture.repo / "tools/git_guard/modules.py").write_text("raise SystemExit(99)")
        self.assertIn("codex #16", fixture.git("work", "backend", "modules"))
        self.assertIn("pool #26", fixture.git("work", "backend", "context", "空闲回收"))
        fixture.git("work", "backend", "context", "未知位置", error="未找到")
        fixture.git("work", "backend", "--strict")

    def test_visibility_not_spelling(self):
        self.files["core/src/dispatch/mod.rs"] = (
            "pub fn send(){} pub mod port {} pub(crate) mod ledger90 {} "
            "pub(in crate) mod shared; mod private;")
        self.files["core/src/chat/mod.rs"] = "use crate::dispatch::{send, port::A};"
        self.assertEqual(m.dependencies(self.files)["chat"], {"dispatch"})
        for name in ("ledger90", "shared", "private"):
            self.files["core/src/chat/mod.rs"] = "use {crate::{dispatch::" + name + "::X}};"
            with self.assertRaisesRegex(SystemExit, "私有"):
                m.dependencies(self.files)

    def test_inline_module_depth(self):
        self.files["core/src/dispatch/mod.rs"] = "use crate::chat::X;"
        for code in ["pub mod probe { pub use super::super::dispatch::X; }",
                     "mod a {mod b {fn f(){super::super::super::dispatch::X();}}}",
                     "use {crate::{dispatch::X}};"]:
            self.files["core/src/chat/mod.rs"] = code
            with self.assertRaisesRegex(SystemExit, "循环"):
                m.dependencies(self.files)
        self.files["core/src/chat/mod.rs"] = "mod probe { use super::dispatch::X; }"
        self.assertEqual(m.dependencies(self.files)["chat"], set())

    def test_declared_anchor_and_move(self):
        ref = "a/old.rs|a/new.rs#preview_git"
        files = {"a/old.rs": "fn f() { proto::preview_git(); }"}
        with self.assertRaisesRegex(SystemExit, "索引"):
            m.resolve(files, ref)
        for path in ("a/new.rs", "a/old.rs"):
            candidate = {**files, path: "// fn preview_git()\npub fn preview_git() {}"}
            self.assertEqual(m.resolve(candidate, ref), (path, "preview_git", 2))
        with self.assertRaisesRegex(SystemExit, "索引"):
            m.resolve({"a/old.rs": "struct preview_git;"}, ref)

    def test_require_real_domain_index(self):
        row = dict(m.catalog()["chat"], root="core/src/chat/", read=["core/src/chat/mod.rs"], peers=[])
        files = {"core/src/chat/mod.rs": ""}
        m.validate({"chat": row}, files, complete=True)
        with self.assertRaisesRegex(SystemExit, "growth"):
            m.validate({"chat": row}, {**files, "core/src/growth/mod.rs": ""}, complete=True)
        ghost = dict(row, root="core/src/ghost/", read=["core/src/ghost/mod.rs"])
        with self.assertRaisesRegex(SystemExit, "ghost"):
            m.validate({"chat": row, "ghost": ghost}, files, complete=True)

    def test_metadata_removal_in_snapshots(self):
        from test_guard import GitPolicy
        fixture = GitPolicy()
        self.addCleanup(fixture.doCleanups)
        fixture.setUp()
        fixture.git("work", "sync")
        fixture.git("switch", "-qc", "chore/998-check-index")
        fixture.git("rm", "-q", m.MAP, m.BUDGET)
        fixture.git("work", "backend", error="禁止删除模块索引")
        # A Git alias in a linked worktree exports GIT_DIR. Changing cwd alone
        # would keep the caller's index instead of the fixture's staged deletion.
        with patch.dict(os.environ, fixture.env, clear=True):
            old = Path.cwd()
            try:
                os.chdir(fixture.repo)
                with self.assertRaisesRegex(SystemExit, "禁止删除模块索引"):
                    backend.check("")
                tree = fixture.git("write-tree").strip()
                commit = fixture.git("commit-tree", tree, "-p", "HEAD", "-m", "deletion probe").strip()
                with self.assertRaisesRegex(SystemExit, "禁止删除模块索引"):
                    backend.check(commit)
            finally:
                os.chdir(old)

    def test_only_cfg_test_reverse_edges_are_not_production(self):
        self.files["core/src/dispatch/mod.rs"] = "mod store; use crate::chat::X;"
        self.files["core/src/chat/mod.rs"] = "#[cfg(test)]\nmod tests;"
        probe = "core/src/chat/tests/facade.rs"
        self.files[probe] = "use crate::dispatch::Grant;"
        self.assertEqual(m.dependencies(self.files)["chat"], set())
        self.files["core/src/chat/mod.rs"] = "mod tests;"
        with self.assertRaisesRegex(SystemExit, "循环"):
            m.dependencies(self.files)
        self.files["core/src/chat/mod.rs"] = "#[cfg(test)]\nmod tests;"
        self.files[probe] = "use crate::dispatch::store::Db;"
        with self.assertRaisesRegex(SystemExit, "私有"):
            m.dependencies(self.files)
