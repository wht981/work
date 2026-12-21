"""Exercise the public CLI, including one faulty case at a time."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent


class Checker(unittest.TestCase):
    def setUp(self):
        self.good = json.loads((ROOT / "good.json").read_text(encoding="utf-8"))
        temp = tempfile.TemporaryDirectory(dir=ROOT)
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "observed.json"

    def compare(self, data, code, fragment):
        raw = data if isinstance(data, str) else json.dumps(data)
        self.path.write_text(raw, encoding="utf-8")
        result = subprocess.run(
            [sys.executable, "-B", ROOT / "check.py", "--check", self.path],
            cwd=self.path.parent, capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, code, result.stdout + result.stderr)
        self.assertIn(fragment, result.stdout + result.stderr)

    def test_isolated_faults(self):
        bad = json.loads((ROOT / "bad.json").read_text(encoding="utf-8"))
        self.assertEqual(bad.keys(), self.good.keys())
        self.compare(self.good, 0, "差异 0 处")
        for name, wrong in bad.items():
            with self.subTest(name=name):
                self.compare({**self.good, name: wrong}, 1, f"拒绝 {name}.")

    def test_missing_and_extra(self):
        self.compare({**self.good, "unknown": {}}, 1, "unknown  多余")
        del self.good["no-grant"]
        self.compare(self.good, 1, "no-grant  缺失")

    def test_correct_count_wrong_target(self):
        self.good["repeat"]["calls"] = ["复检:乙:B:回车:r1"]
        self.compare(self.good, 1, "repeat.calls")

    def test_draft_fields(self):
        for field, value in [("selection", [0, 0]), ("sent", 0),
                             ("focus", "报告"), ("unexpected", "额外内容")]:
            with self.subTest(field=field):
                draft = self.good["restore"]
                changed = {**draft, "visible": {**draft["visible"], field: value}}
                self.compare({**self.good, "restore": changed}, 1, f"restore.visible.{field}")

    def test_invalid_json_or_shape(self):
        for raw in ['{"a":1,"a":2}', '[]', '{', '{"x":NaN}']:
            with self.subTest(raw=raw):
                self.compare(raw, 2, "无效")


if __name__ == "__main__":
    unittest.main()
