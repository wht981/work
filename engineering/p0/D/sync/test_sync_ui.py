import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from sync_ui import git, sync


class DesignSync(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="work-d-ui-")
        self.addCleanup(temp.cleanup)
        self.repo = Path(temp.name)
        self.target = self.repo / "report.md"
        self.manifest = self.repo / "manifest.json"
        self.kinds = self.repo / "kinds.json"
        self.config = json.loads(Path(__file__).with_name("kinds.json").read_text())
        self.save_kinds()
        self.items = []
        git(self.repo, "init", "-q", "-b", "research/81-examples")
        self.row = self.add("Control", "component", [])
        self.first = self.commit()

    def save_kinds(self):
        self.kinds.write_text(json.dumps(self.config))

    def save_manifest(self):
        self.manifest.write_text(json.dumps(self.items))

    def add(self, name, kind, uses):
        self.items.append(dict(id=name, kind=kind, issue=81, branch="research/81-examples",
                               root="example", watch=[name + ".html"], uses=uses))
        self.save_manifest()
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
        self.manifest.write_text(json.dumps(self.items * 2))
        with self.assertRaisesRegex(ValueError, "重复"):
            self.run_sync()
        self.items[0]["uses"] = ["Unknown"]
        self.save_manifest()
        with self.assertRaisesRegex(ValueError, "复用"):
            self.run_sync()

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
        self.save_manifest()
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

    def test_kind_lifecycle_and_dangling_references(self):
        self.config["kinds"]["motion"] = "动效"
        self.save_kinds()
        self.add("Fade", "motion", [])
        self.items[0]["uses"] = ["Fade"]
        self.save_manifest()
        self.commit()
        self.run_sync()
        self.assertIn("Fade · 动效", self.target.read_text())
        self.config["kinds"]["motion"] = "过渡动画"
        self.save_kinds()
        self.assertEqual(1, self.run_sync("check")[0])
        self.run_sync()
        self.assertIn("Fade · 过渡动画", self.target.read_text())
        before = self.target.read_bytes()
        del self.config["kinds"]["motion"]
        self.save_kinds()
        with self.assertRaisesRegex(ValueError, "Fade.*motion"):
            self.run_sync()
        self.items.pop()
        self.save_manifest()
        with self.assertRaisesRegex(ValueError, "Control.*Fade"):
            self.run_sync()
        self.assertEqual(before, self.target.read_bytes())
        self.items[0]["uses"] = []
        self.save_manifest()
        self.run_sync()
        self.assertNotIn("Fade", self.target.read_text())
        self.assertTrue((self.repo / "example/ui/Fade.json").is_file())

    def test_split_merge_reuse_and_remove_unused_kind(self):
        self.add("Panel", "page", ["Control"])
        self.add("Edit", "flow", ["Panel"])
        self.commit()
        self.run_sync()
        original = self.target.read_bytes()
        self.add("Field", "component", [])
        self.add("Action", "component", [])
        self.items[1]["uses"] = ["Field", "Action"]
        self.save_manifest()
        self.commit()
        self.run_sync()
        self.assertEqual(2, self.target.read_text().count("其他条目 Edit、Panel"))
        self.items = self.items[:3]
        self.items[1]["uses"] = ["Control"]
        self.save_manifest()
        self.run_sync()
        self.assertEqual(original, self.target.read_bytes())
        self.items.pop()
        self.save_manifest()
        del self.config["kinds"]["flow"]
        self.save_kinds()
        self.run_sync()
        self.assertNotIn("Edit", self.target.read_text())
        self.assertIn("Panel", self.target.read_text())

    def test_invalid_registry_keeps_snapshot(self):
        self.run_sync()
        before = self.target.read_bytes()
        for raw in ['{}', '{"schema":2,"kinds":{}}', '{"schema":true,"kinds":{}}',
                    '{"schema":1,"kinds":{"component":"A","component":"B"}}',
                    '{"schema":1,"kinds":{"component":"A","page":"A"}}',
                    '{"schema":1,"kinds":{"component":"  "}}',
                    '{"schema":1,"kinds":{"component":"A","bad key":"B"}}']:
            with self.subTest(raw=raw):
                self.kinds.write_text(raw)
                with self.assertRaises(ValueError):
                    self.run_sync()
                self.assertEqual(before, self.target.read_bytes())

    def test_kind_migration_keeps_references_and_history(self):
        self.add("Panel", "page", ["Control"])
        old = self.commit()
        self.run_sync()
        self.config["kinds"]["screen"] = "界面"
        self.save_kinds()
        self.items[1]["kind"] = "screen"
        self.save_manifest()
        with self.assertRaisesRegex(ValueError, "Panel.*kind"):
            self.run_sync()
        file = "example/ui/Panel.json"
        prior = json.loads(git(self.repo, "show", old + ":" + file))
        self.save(dict(prior, kind="screen", revision="B"))
        self.commit()
        del self.config["kinds"]["page"]
        self.save_kinds()
        self.run_sync()
        report = self.target.read_text()
        self.assertIn("Panel · 界面 · B", report)
        self.assertIn("其他条目 Panel", report)
        self.assertEqual("page", json.loads(git(self.repo, "show", old + ":" + file))["kind"])

    def test_list_and_shrink_to_empty_without_deleting_sources(self):
        self.assertIn("component · 组件 · 1 项 Control", self.run_sync("list")[1])
        self.assertFalse(self.target.exists())
        self.items.clear()
        self.save_manifest()
        self.config["kinds"].clear()
        self.save_kinds()
        self.assertIn("未启用类型", self.run_sync("list")[1])
        self.run_sync()
        self.assertIn("当前没有登记", self.target.read_text())
        self.assertTrue((self.repo / "example/ui/Control.json").exists())

    def test_registry_change_during_wait(self):
        self.run_sync()
        before = self.target.read_bytes()

        def change(_seconds):
            self.config["kinds"]["component"] = "控件"
            self.save_kinds()

        with patch("sync_ui.time.sleep", side_effect=change), self.assertRaisesRegex(ValueError, "类型"):
            sync(self.repo, self.manifest, self.target, "write", wait=10)
        self.assertEqual(before, self.target.read_bytes())

    def test_notes_are_text_only(self):
        self.row.update(candidates=["[link](https://example.invalid) <img>"])
        self.save(self.row)
        self.commit()
        report = self.run_sync("read")[1]
        self.assertNotIn("[link](", report)
        self.assertNotIn("<img>", report)


if __name__ == "__main__":
    unittest.main()
