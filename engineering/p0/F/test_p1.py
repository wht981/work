"""R2 regression tests. Only synthetic data and local Python subprocesses."""
import copy
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import p1

ROOT = Path(__file__).resolve().parent


class Boundary(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.good = json.loads((ROOT / "p1-good.json").read_text(encoding="utf-8"))
        cls.expected = p1.expectations()

    def reject(self, name, field, value):
        data = copy.deepcopy(self.good)
        target = data[name]
        keys = field.split(".")
        for key in keys[:-1]:
            target = target[key]
        target[keys[-1]] = value
        paths = [key for key, _ in p1.differences(self.expected, data)]
        self.assertEqual(paths, [f"{name}.{field}"])

    def test_inputs_exclude_answers(self):
        raw = subprocess.check_output([sys.executable, "-B", ROOT / "p1.py", "--inputs"])
        inputs = json.loads(raw)
        self.assertEqual(inputs.keys(), self.good.keys())
        for case in inputs.values():
            self.assertEqual(set(case), {"initial", "events"})

    def test_good(self):
        self.assertEqual(list(p1.differences(self.expected, self.good)), [])

    def test_zero_means_both(self):
        for name in ("manual-defer", "manual-return", "no-grant", "forged",
                     "expired", "revoked", "changed", "scope", "external-c"):
            with self.subTest(case=name):
                self.reject(name, "starts", ["h1:service1"])
                self.reject(name, "calls", ["h1:复检:甲:B:回车:r1"])
                self.reject(name, "reads", ["h1:查询:r3"])

    def test_reuse_and_conflict(self):
        for name in ("repeat", "collision", "spent"):
            with self.subTest(case=name):
                self.reject(name, "calls", self.good[name]["calls"] * 2)
                self.reject(name, "starts", [])
        self.reject("collision", "visible.second", "已有受理单1")
        self.reject("repeat", "visible.second", "受理单2")

    def test_ack_loss(self):
        self.reject("reopen", "calls", self.good["reopen"]["calls"] * 2)
        self.reject("reopen", "calls", ["h2:调查:甲:B:断线:r3"])
        self.reject("reopen", "visible.status", "已完成")
        self.reject("reconcile", "reads", [])
        self.reject("reconcile", "reads", ["h1:查询:r9"])
        self.reject("reconcile", "calls", self.good["reconcile"]["calls"] * 2)
        self.reject("reconcile", "visible.retry", True)

    def test_cold_return(self):
        name = "manual-return"
        self.reject(name, "hosts", ["start:h1", "close-window:h1", "show:h1", "exit:h1"])
        self.reject(name, "hosts", ["start:h1", "start:h2", "exit:h1", "exit:h2"])
        for when in ("returned", "reopened"):
            for key, value in (("selection", [11, 11]), ("text", ""), ("anchor", "第一段"),
                               ("sent", True), ("revision", 3), ("document", "架构@B"),
                               ("decision", "暂缓@C")):
                with self.subTest(when=when, key=key):
                    self.reject(name, f"visible.{when}.{key}", value)

    def test_cli_rejects_unobserved_start_count(self):
        data = copy.deepcopy(self.good)
        del data["no-grant"]["starts"]
        with tempfile.TemporaryDirectory(dir=ROOT) as folder:
            path = Path(folder) / "sample.json"
            path.write_text(json.dumps(data), encoding="utf-8")
            result = subprocess.run([sys.executable, "-B", ROOT / "p1.py", "--check", path],
                                    cwd=folder, capture_output=True, text=True)
            self.assertEqual(result.returncode, 1)
            self.assertIn("no-grant.starts", result.stdout)


if __name__ == "__main__":
    unittest.main(verbosity=2)
