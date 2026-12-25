import unittest
from unittest.mock import patch

from module_guides import INDEX, guides, audit, show
from contextlib import redirect_stdout
from io import StringIO

GUIDE = """## 模块边界
- 稳定约束 旧版本不得覆盖当前修订
- 当前实现 入口集中核对当前版本
- 演化条件 多个调用方重复裁决时复核
- 入口 `mod.rs#apply`
- 反例 `tests.rs#reject_old`
"""
DOMAIN = "core/src/chat/"
DOC = DOMAIN + "README.md"


def fixture():
    return {INDEX: "# Modules", DOC: GUIDE, DOMAIN + "mod.rs": "pub fn apply() {}\n#[cfg(test)] mod tests;",
            DOMAIN + "tests.rs": "#[test]\nfn reject_old() {}"}


class GuideTest(unittest.TestCase):
    def test_fields_are_required(self):
        self.assertIn(DOMAIN, guides(fixture()))
        for bad in ("", GUIDE * 2, "```md\n" + GUIDE + "```", "<!--" + GUIDE + "-->",
                    GUIDE.replace("稳定约束", "TODO"), GUIDE.replace("演化条件", "其他"),
                    GUIDE.replace("入口", "缺失"), GUIDE.replace("mod.rs", "../other/mod.rs")):
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                guides({**fixture(), DOC: bad})

    def test_declarations_and_tests_are_not_just_substrings(self):
        for code in ("// fn apply(){}", 'const S: &str = "fn apply()";', "fn apple() {}",
                     "#[test] fn apply() {}", "fn apply() {} fn apply() {}"):
            with self.subTest(code=code), self.assertRaises(SystemExit):
                guides({**fixture(), DOMAIN + "mod.rs": code})
        with self.assertRaises(SystemExit):
            guides({**fixture(), DOMAIN + "tests.rs": "fn reject_old() {}"})

    def test_recursive_navigation(self):
        files = fixture()
        files[DOC] += "[内部](a/README.md)\n"
        for name in ("a", "a/b"):
            files[DOMAIN + name + "/mod.rs"] = "fn apply() {}"
            files[DOMAIN + name + "/README.md"] = GUIDE.replace("mod.rs", name + "/mod.rs")
        with self.assertRaisesRegex(SystemExit, "链接子模块"):
            guides(files)
        files[DOMAIN + "a/README.md"] += "[内部](b/README.md)"
        out = StringIO()
        with redirect_stdout(out):
            show(files, DOMAIN, DOMAIN + "a/b/mod.rs")
        self.assertIn("a/b/README.md", out.getvalue())
        files[DOMAIN + "a/b/README.md"] = GUIDE
        with self.assertRaisesRegex(SystemExit, "子模块内"):
            guides(files)

    def test_transition_requires_real_readme_and_one_owner(self):
        data = {k.replace("/chat/", "/events/"): v for k, v in fixture().items()}
        data[INDEX] = GUIDE.replace("模块边界", "events").replace("mod.rs", "mod.rs|new.rs")
        doc = DOC.replace("/chat/", "/events/")
        data[doc] = "legacy"
        guides(data)
        data["core/src/events/new.rs"] = "pub fn apply() {}"
        with self.assertRaises(SystemExit):
            guides(data)
        data[doc] = GUIDE
        guides(data)
        del data[doc]
        with self.assertRaises(SystemExit):
            guides(data)

    @patch("module_guides.exists", return_value=True)
    @patch("module_guides.git")
    def test_pre_rollout_history_and_deletion(self, history, exists):
        history.return_value = b""
        self.assertEqual(audit({}, "HEAD"), {})
        history.return_value = b"older"
        with self.assertRaisesRegex(SystemExit, "移除"):
            audit({}, "HEAD")
