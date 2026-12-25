from collections import Counter
from contextlib import contextmanager, redirect_stdout
from io import StringIO
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import evolution as ev
from guard import git, value
from module_guides import INDEX, guides
from review import verify
from test_module_guides import DOC, DOMAIN, GUIDE, fixture


@contextmanager
def repository():
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    with patch.dict(os.environ, env, clear=True), tempfile.TemporaryDirectory() as tmp:
        cwd = Path.cwd()
        try:
            os.chdir(tmp)
            git("init", "-q", "-b", "main")
            git("config", "user.name", "guide tests")
            git("config", "user.email", "test@example.invalid")
            for path, body in fixture().items():
                Path(path).parent.mkdir(parents=True, exist_ok=True)
                Path(path).write_text(body)
            git("add", ".")
            git("commit", "-qm", "initial")
            yield
        finally:
            os.chdir(cwd)


class EvolutionTest(unittest.TestCase):
    def test_changes_and_noise(self):
        old = fixture()
        old["core/src/help/mod.rs"] = "pub fn lookup() {}"
        new = dict(old)
        new[DOMAIN + "tests.rs"] += "\n#[test] fn example() {}"
        self.assertEqual(ev.analyze(old, new), {})
        path = DOMAIN + "mod.rs"
        new[path] += "\npub fn start(){crate::help::lookup();}" + "\n" * 101
        new["core/src/help/mod.rs"] += "\nfn internal() {}"
        recent = Counter({(path, "core/src/help/mod.rs"): 3}), Counter({path: 3}), 3
        warnings = " ".join(ev.analyze(old, new, recent)[DOMAIN])
        for match in ("实现净增", "公开声明", "新增依赖 help", "跨域", "反复同改", "多次增长"):
            self.assertIn(match, warnings)

    def test_answer_is_per_domain_and_does_not_require_split(self):
        for action in ev.CHOICES:
            ev.check_answers(["chat=" + action + " 旧版本拒绝仍由同一入口负责"], {"chat"})
        for bad in ([], ["chat=保留 ok"], ["chat=其他 旧版本拒绝仍由同一入口负责"],
                    ["other=保留 旧版本拒绝仍由同一入口负责"],
                    ["chat=保留 旧版本拒绝仍由同一入口负责"] * 2):
            with self.assertRaises(SystemExit):
                ev.check_answers(bad, {"chat"})

    def test_independent_evidence(self):
        head = "f" * 40
        body = f"Review-Head: {head}\nReview-By: peer\nReview-Result: pass\nReview-Evidence: simulated old versions\n"
        task = dict(owner="writer", boundary=["chat=保留 旧版本拒绝仍由同一入口负责"])
        def check(extra):
            verify(dict(head=dict(sha=head), body=body + extra), task)
        check("Review-Boundary: chat=核过旧版本反例，错误写入已被拦截")
        for invalid in ("", "Review-Boundary: chat=ok", "Review-Boundary: " + task["boundary"][0],
                        "Review-Boundary: project=核过旧版本反例，错误写入已被拦截"):
            with self.assertRaises(SystemExit):
                check(invalid)

    def test_index_commit_and_live_worktree(self):
        with repository():
            Path(DOC).write_text(GUIDE.replace("apply", "missing"))
            git("add", DOC)
            tree = value("write-tree")
            Path(DOC).write_text(GUIDE)
            guides(ev.snapshot(None))
            guides(ev.snapshot("HEAD"))
            for ref in ("", tree):
                with self.assertRaisesRegex(SystemExit, "入口失效"):
                    guides(ev.snapshot(ref))
            git("add", DOC)
            base = value("rev-parse", "HEAD")
            for n in range(3):
                for f in ("mod.rs", "neighbor.rs"):
                    with Path(DOMAIN + f).open("a") as file:
                        file.write(f"\nfn f{n}() {{}}\n")
                git("add", ".")
                git("commit", "-qm", "update")
            head = value("rev-parse", "HEAD")
            ev.enforce({}, base, base)
            with self.assertRaisesRegex(SystemExit, "缺少模块边界"):
                ev.enforce({}, base, head)
            ev.enforce(dict(boundary=["chat=保留 原入口处理版本校验且拒绝旧写"]), base, head)
            out = StringIO()
            with redirect_stdout(out):
                ev.main(["--daily"])
            self.assertIn("反复同改 3 次", out.getvalue())
            with self.assertRaises(subprocess.CalledProcessError):
                ev.main(["--head=--help"])
