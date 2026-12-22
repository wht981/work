import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from sync_ui import git, sources, sync


class DesignSync(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="work-d-ui-")
        self.addCleanup(temp.cleanup)
        self.repo = Path(temp.name)
        self.target = self.repo / "report.md"
        self.manifest = self.repo / "manifest.json"
        self.items = []
        git(self.repo, "init", "-q", "-b", "research/81-examples")
        self.row = self.add("Control", "component", [])
        self.first = self.commit()

    def add(self, name, kind, uses):
        self.items.append(dict(id=name, kind=kind, issue=81, branch="research/81-examples",
                               root="example", watch=[name + ".html"], uses=uses))
        self.manifest.write_text(json.dumps(self.items))
        folder = self.repo / "example"
        (folder / "ui").mkdir(parents=True, exist_ok=True)
        (folder / (name + ".html")).write_text("synthetic")
        data = dict(schema=1, id=name, kind=kind, issue=81, revision="A", entry=name + ".html",
                    change="显示设置状态", reason="避免误操作", behavior=["原位返回"],
                    evidence=["合成检查"], limits=["未测触屏"], candidates=[], confirmation=None)
        self.save(data)
        return data

    def save(self, data):
        (self.repo / "example/ui" / (data["id"] + ".json")).write_text(json.dumps(data))

    def commit(self):
        git(self.repo, "add", "example")
        git(self.repo, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "commit", "-qm", "test: synthetic UI")
        return git(self.repo, "rev-parse", "HEAD")

    def run_sync(self, mode="write"):
        with contextlib.redirect_stdout(io.StringIO()) as out:
            result = sync(self.repo, self.manifest, self.target, mode)
        return result, out.getvalue()

    def test_multi_page_impact_and_no_extra_registration(self):
        self.add("Settings", "page", ["Control"])
        self.add("Profile", "page", ["Control"])
        self.add("Schedule", "page", ["Settings"])
        self.add("EditSchedule", "flow", ["Schedule"])
        self.commit()
        self.run_sync()
        report = self.target.read_text()
        self.assertIn("受影响的其他条目 EditSchedule、Profile、Schedule、Settings", report)
        self.assertIn("未记录本人确认", report)
        self.assertNotIn("TaskRow", report)

    def test_draft_ignored_and_committed_change_seen_without_writing(self):
        self.run_sync()
        original = self.target.read_bytes()
        self.row.update(revision="B", change="保存后保留位置")
        self.save(self.row)
        self.assertEqual(0, self.run_sync("check")[0])
        self.commit()
        self.assertEqual(1, self.run_sync("check")[0])
        self.assertIn("保存后保留位置", self.run_sync("read")[1])
        self.assertEqual(original, self.target.read_bytes())
        self.run_sync()
        self.assertIn("一致", self.run_sync()[1])

    def test_stale_and_reused_revision(self):
        self.run_sync()
        original = self.target.read_bytes()
        (self.repo / "example/Control.html").write_text("revision B")
        self.commit()
        with self.assertRaisesRegex(ValueError, "实现比记录新"):
            self.run_sync()
        self.row.update(reason="增加保存状态")
        self.save(self.row)
        self.commit()
        with self.assertRaisesRegex(ValueError, "修订号"):
            self.run_sync()
        self.assertEqual(original, self.target.read_bytes())

    def test_confirmation_bound_to_evidence_and_version(self):
        self.row.update(confirmation=dict(revision="A", commit=self.first, scope="返回位置"))
        self.save(self.row)
        self.commit()
        self.assertIn("局部确认", self.run_sync("read")[1])
        self.row.update(behavior=["关闭后到首页"])
        self.save(self.row)
        self.commit()
        with self.assertRaisesRegex(ValueError, "旧确认"):
            self.run_sync()

    def test_bad_source_does_not_replace_snapshot(self):
        self.run_sync()
        original = self.target.read_bytes()
        other = self.add("Profile", "page", ["Control"])
        other.update(issue=1)
        self.save(other)
        self.commit()
        with self.assertRaisesRegex(ValueError, "Profile.*issue"):
            self.run_sync()
        self.assertEqual(original, self.target.read_bytes())

    def test_reject_duplicate_items_and_unregistered_reuse(self):
        with self.assertRaisesRegex(ValueError, "重复"):
            sources(json.dumps(self.items * 2))
        self.items[0]["uses"] = ["Unknown"]
        with self.assertRaisesRegex(ValueError, "复用"):
            sources(json.dumps(self.items))

    def test_missing_entry_and_wrong_version(self):
        self.row.update(entry="../other.html")
        self.save(self.row)
        self.commit()
        with self.assertRaisesRegex(ValueError, "相对路径"):
            self.run_sync()
        self.row.update(schema=2, entry="Control.html")
        self.save(self.row)
        self.commit()
        with self.assertRaisesRegex(ValueError, "格式版本"):
            self.run_sync()

    def test_run_from_nested_directory(self):
        nested = self.repo / "example/ui"
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(0, sync(nested, self.manifest, self.target, "write"))
        self.assertIn(self.first, self.target.read_text())

    def test_missing_branch_preserves_previous_snapshot(self):
        self.run_sync()
        original = self.target.read_bytes()
        self.items[0]["branch"] = "research/81-missing"
        self.manifest.write_text(json.dumps(self.items))
        with self.assertRaises(ValueError):
            self.run_sync()
        self.assertEqual(original, self.target.read_bytes())

    def test_unrelated_edit_does_not_invalidate_delivery(self):
        self.run_sync()
        (self.repo / "example/other.txt").write_text("not a UI input")
        self.commit()
        self.assertEqual(0, self.run_sync("check")[0])

    def test_active_sync_updates_on_next_commit_only(self):
        self.run_sync()

        def deliver(_seconds):
            self.row.update(revision="B", change="返回弹窗入口")
            self.save(self.row)
            self.commit()

        with patch("sync_ui.time.sleep", side_effect=deliver) as tick, contextlib.redirect_stdout(io.StringIO()):
            sync(self.repo, self.manifest, self.target, "write", wait=10)
        self.assertEqual(1, tick.call_count)
        self.assertIn("返回弹窗入口", self.target.read_text())

    def test_active_sync_preserves_concurrent_edits(self):
        self.run_sync()

        def concurrent(_seconds):
            self.target.write_text("other revision")
            self.row.update(revision="B")
            self.save(self.row)
            self.commit()

        with patch("sync_ui.time.sleep", side_effect=concurrent), self.assertRaisesRegex(ValueError, "快照已被修改"):
            sync(self.repo, self.manifest, self.target, "write", wait=10)
        self.assertEqual("other revision", self.target.read_text())

    def test_notes_are_text_only(self):
        self.row.update(candidates=["[link](https://example.invalid) <img>"])
        self.save(self.row)
        self.commit()
        report = self.run_sync("read")[1]
        self.assertNotIn("[link](", report)
        self.assertNotIn("<img>", report)


if __name__ == "__main__":
    unittest.main()
