"""Small Cargo JSON fixtures, runnable before npm ci and without a Rust toolchain."""
import io
import json
from unittest.mock import patch
from contextlib import redirect_stderr, redirect_stdout
import unittest

import lint


def diagnostic(code, source, line=1, path="contracts/src/api/tests.rs", level="warning"):
    return json.dumps({"reason": "compiler-message", "message": {
        "code": {"code": code}, "level": level, "message": "example",
        "spans": [{"is_primary": True, "file_name": path, "line_start": line,
                   "column_start": 5, "text": [{"text": s} for s in source.splitlines()]}]}})


class Lint(unittest.TestCase):
    def check_stream(self, *lines, finish=True):
        if finish:
            lines += (json.dumps({"reason":"build-finished", "success": True}),)
        out = io.StringIO()
        with redirect_stdout(out), redirect_stderr(out):
            ok = lint.report(lines, False)
        return ok, out.getvalue()

    def test_require_terminal_success(self):
        good = '{"reason":"build-finished","success":true}'
        bad = '{"reason":"build-finished","success":false}'
        partial = '{"reason":"compiler-artifact"}'
        for seq in [(), (partial,), (bad,), (good, bad), (bad, good), (good, good),
                    (good, partial), ('{"reason":"build-finished","success":1}',)]:
            with self.subTest(seq=seq):
                ok, output = self.check_stream(*seq, finish=False)
                self.assertFalse(ok)
                self.assertNotIn("提示 0 处", output)
        self.assertTrue(self.check_stream(partial, good, finish=False)[0])

    def test_existing_tests_only(self):
        code = "clippy::never_loop"
        self.assertEqual(len(lint.KNOWN), 2)
        for source in lint.KNOWN:
            old = diagnostic(code, source)
            self.assertTrue(self.check_stream(old, old)[0])  # duplicated across targets
            self.assertFalse(self.check_stream(old, diagnostic(code, source, 99))[0])
            self.assertFalse(self.check_stream(diagnostic(code, source, path="core/src/lib.rs"))[0])
            self.assertFalse(self.check_stream(diagnostic(code, source.replace("panic!", "break")))[0])

    def test_warnings_and_errors(self):
        msg = diagnostic("clippy::cognitive_complexity", "fn large() {}")
        ok, out = self.check_stream(msg, msg)
        self.assertTrue(ok)
        self.assertIn("cognitive_complexity", out)
        self.assertIn("1 处", out)
        for code, level in [("E0425", "error"), ("unknown_lints", "warning")]:
            ok, out = self.check_stream(diagnostic(code, "", level=level))
            self.assertFalse(ok)
            self.assertIn(code, out)

    @patch("lint.sys.argv", ["lint.py"])
    @patch("lint.sys.platform", "linux")
    @patch("lint.subprocess.Popen")
    def test_cargo_failure_and_configuration(self, popen):
        cargo = popen.return_value.__enter__.return_value
        cargo.stdout = []
        cargo.returncode = 101
        with redirect_stdout(io.StringIO()):
            self.assertEqual(lint.main(), 101)
        command = popen.call_args.args[0]
        for token in ("clippy", "--workspace", "--locked", "--all-targets",
                      "clippy::cognitive_complexity", "clippy::excessive_nesting"):
            self.assertIn(token, command)
