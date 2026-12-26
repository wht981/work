import json
import subprocess
import sys
import unittest
from pathlib import Path

from thread_titles import PLAN, audit, catalog, expected, verify_remote


class ThreadTitles(unittest.TestCase):
    def setUp(self):
        self.plan = PLAN.read_text(encoding="utf-8")
        self.table = catalog(self.plan)

    def test_assignments(self):
        self.assertEqual(expected(self.table, 23), "P0-G · Task 组件原型 #23")
        self.assertEqual(expected(self.table, 24), "P0-H · Project / Files 组件原型 #24")
        self.assertEqual(expected(self.table, 90, True), "P2-O · 统一 Lint 独立审查 #90")
        self.assertEqual(expected(self.table, 91, True), "P2-P · 材料模块深化独立审查 #91")
        self.assertEqual(expected(self.table, 102), "P2-U · 交付模块深化 #102")

    def test_rollover_and_phase_reset(self):
        self.assertEqual(expected(self.table, 104), "P2-V · 模块演化与 README 检查 #104")
        self.assertEqual(expected(self.table, 110), "P2-AA · Harness 模块深化 #110")
        self.assertEqual(expected(self.table, 113, True), "P2-AD · 八域集成模块深化独立审查 #113")
        self.assertEqual(self.table[17][0], "P3-A")
        verify_remote("P2-AA", {"title": "[P2-AA] Harness 模块深化",
                                "milestone": {"title": "P2 · 模块实现"}})
        for label in ("A", "Z", "AB", "Aa", "AA1", "AAA"):
            with self.subTest(label=label), self.assertRaises(ValueError):
                catalog(self.plan.replace("| P2-AA |", f"| P2-{label} |"))

    def test_table_errors(self):
        for before, after in [
            ("| P2-R |", "| P2-Q |"), ("| P2-R |", "| P2-Z |"),
            ("issues/97)", "issues/98)"), ("| P2-R |", "| P2-R1 |"),
            ("[#98](https://github.com/wht981/work/issues/98)",
             "[#97](https://github.com/wht981/work/issues/97)"),
            ("| 事件模块深化 |", "| 事件模块深化 #9 |"),
        ]:
            with self.subTest(before=before, after=after), self.assertRaises(ValueError):
                catalog(self.plan.replace(before, after))

    def test_remote_identity(self):
        for prefix in ("[P2]", "[P2-Q]", ""):
            verify_remote("P2-Q", {"title": prefix + "派发", "milestone": {"title": "P2 · 模块实现"}})
        for title, milestone in [("[P2-Z] 派发", "P2"), ("[P3] 派发", "P2"),
                                 ("派发", "P20"), ("派发", "")]:
            with self.assertRaises(ValueError):
                verify_remote("P2-Q", {"title": title, "milestone": {"title": milestone}})

    def test_role_and_issue_are_independent_of_title(self):
        author = dict(issue=97, review=False, title="P2-Q · 执行派发模块深化 #97")
        review = dict(issue=97, review=True, title="P2-Q · 执行派发模块深化独立审查 #97")
        self.assertIn("2 个", audit(self.table, [author, review]))
        for bad in [[], [author, author], [dict(author, issue=98)], [dict(author, review=True)],
                    [dict(author, title="Work · Dispatch 模块深化 #97")],
                    [dict(author, issue=9999)], [dict(author, review=1)], [None]]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                audit(self.table, bad)

    def test_offline_entry(self):
        entry = Path(__file__).with_name("issues.py")

        def cli(*args, rows=None):
            return subprocess.run([sys.executable, "-EsB", str(entry), "title", *args],
                                  input=json.dumps(rows), capture_output=True, text=True,
                                  cwd=entry.parent)

        title = "P2-T · 协作模块深化 #101"
        self.assertEqual(cli("101").stdout.strip(), title)
        self.assertEqual(cli("101", "--check", title).returncode, 0)
        self.assertNotEqual(cli("102", "--check", title).returncode, 0)
        self.assertNotEqual(cli("99999").returncode, 0)
        rows = [dict(issue=101, review=False, title=title)]
        self.assertEqual(cli("--audit", rows=rows).returncode, 0)
        self.assertNotEqual(cli("--audit", "--live", rows=rows).returncode, 0)
