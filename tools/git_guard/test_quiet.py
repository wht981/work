"""Quiet development regressions. No installed browser, accounts or network required."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from quiet import check_text, isolated
from lifecycle import enforce

TOOLS = Path(__file__).resolve().parents[1] / "quiet"
sys.path.insert(0, str(TOOLS))
import ego

CASES = json.loads(Path(__file__).with_name("quiet-cases.json").read_text())


class Quiet(unittest.TestCase):
    def test_lint_examples(self):
        for path, text in CASES["blocked"]:
            with self.subTest(path=path), self.assertRaisesRegex(SystemExit, "Work Quiet"):
                check_text(path, text)
        for path, text in CASES["allowed"]:
            check_text(path, text)

    def test_automatic_scripts_and_nested_aliases(self):
        def check(**scripts):
            check_text("module/package.json", json.dumps(dict(scripts=scripts)))
        for cmd in CASES["scripts"]:
            with self.subTest(cmd=cmd), self.assertRaises(SystemExit):
                check(test="npm run helper", helper=cmd)
        with self.assertRaises(SystemExit):
            check(test="npm run helper", helper="node qa", posthelper=CASES["scripts"][0])
        check(test="node --test", preview="electron .", start="electron .")
        check(test="npm run helper", helper="npm run test")
        for path in ["tools/quiet/web.cjs", "engineering/QUIET.md"]:
            with self.assertRaises(SystemExit):
                enforce(dict(branch="feature/42-task", scope=[path]), [path], False)

    def test_run_isolation_and_cleanup(self):
        with patch.dict(os.environ, {"WORK_PREVIEW": "1", "PWDEBUG": "console", "HEADED": "1"}):
            with isolated() as a, isolated() as b:
                self.assertNotEqual(a["WORK_TEST_ROOT"], b["WORK_TEST_ROOT"])
                self.assertTrue(Path(a["TMPDIR"]).is_dir())
                self.assertEqual(a["WORK_TEST_ROOT"], a["TMPDIR"])
                for k in ("WORK_PREVIEW", "PWDEBUG", "HEADED"):
                    self.assertNotIn(k, a)
                self.assertEqual(a["PLAYWRIGHT_HTML_OPEN"], "never")
                self.assertEqual(a["PORT"], "0")
            self.assertFalse(Path(a["TMPDIR"]).exists())
            self.assertEqual(os.environ["WORK_PREVIEW"], "1")

    def test_runner_and_preview_gate(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d)
            (path / "package.json").write_text(json.dumps({"scripts": {
                "test": "node assert.cjs", "test:e2e": "node -e 'process.exit(7)'",
                "preview": "node -e 'process.exit(0)'"}}))
            (path / "assert.cjs").write_text("""
const e = process.env
if (e.WORK_QUIET !== '1' || e.PWDEBUG || e.WORK_PREVIEW || !e.WORK_TEST_ROOT) process.exit(1)
""")
            def invoke(*args, ci=""):
                return subprocess.run([sys.executable, str(TOOLS / "run.py"), *args, "--dir", d],
                                      env={**os.environ, "CI": ci, "PWDEBUG": "1",
                                           "WORK_PREVIEW": "1", "WORK_QUIET": ""}, capture_output=True, text=True)
            result = invoke("test")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotEqual(invoke("e2e").returncode, 0)
            self.assertIn("缺少", invoke("visual").stderr)
            self.assertNotEqual(invoke("preview").returncode, 0)
            self.assertNotEqual(invoke("preview", "--manual", ci="true").returncode, 0)
            self.assertEqual(invoke("preview", "--manual").returncode, 0)

    def test_ego_requires_local_target_and_explicit_non_ci(self):
        for url in ("https://example.org", "file:///tmp/page", "http://user@127.0.0.1:3000/",
                    "http://127.0.0.1:3000/?value=1", "http://127.0.0.1:3000.example.org/"):
            with self.subTest(url=url), self.assertRaises(ValueError):
                ego.validate(url, "test")
        ego.validate("http://127.0.0.1:8000/app", "test")
        with patch.dict(os.environ, CI="true"), patch.object(sys, "argv", ["ego.py"]), \
                patch.object(ego, "round_trip") as execute, patch("sys.stderr"):
            with self.assertRaises(SystemExit):
                ego.main()
            execute.assert_not_called()

    @patch("ego.subprocess.run")
    def test_ego_two_rounds_private_name_and_takeover(self, run):
        def fake(cmd, input, **kwargs):
            self.assertEqual(cmd, ["ego-browser", "nodejs"])
            if "createTaskSpace" in input:
                cfg = json.loads(input.splitlines()[0].split(" = ", 1)[1])
                self.assertEqual(cfg["expected"], 'x"\\n')
                self.name = cfg["name"]
                marker = "verified "
            else:
                self.assertIn("finish({keep: []})", input)
                self.assertIn(json.dumps(self.name), input)
                marker = "finished "
            return subprocess.CompletedProcess(cmd, 0, "", marker + self.name + "\n")
        run.side_effect = fake
        ego.verify("ego-browser", "http://127.0.0.1:3888/", 'x"\\n', None)
        self.assertEqual(run.call_count, 2)
        run.reset_mock()
        run.side_effect = None
        run.return_value = subprocess.CompletedProcess([], 1, "", "user_control")
        with self.assertRaises(SystemExit):
            ego.verify("ego-browser", "http://127.0.0.1:3888/", "ok", None)
        self.assertEqual(run.call_count, 1)
