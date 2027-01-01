"""No actual executable, account, or network."""
import json
import unittest
from unittest.mock import patch

import handshake
import offline


class Probes(unittest.TestCase):
    def test_absence(self):
        with patch.object(handshake.shutil, "which", return_value=None), \
                patch.object(handshake, "first_line", side_effect=AssertionError):
            row = handshake.probe("kimi")
            self.assertEqual(row["reason"], "no_cli_on_path")
            self.assertEqual(row["model_calls"], 0)

    def simulate(self, response):
        with patch.object(handshake, "binary", return_value="fixture"), \
                patch.object(handshake.sys, "platform", "darwin"), \
                patch.object(handshake.Path, "is_file", return_value=True), \
                patch.object(handshake.tempfile, "TemporaryDirectory") as tmp, \
                patch.object(handshake, "first_line", side_effect=[b"1.19.6", response]) as calls:
            tmp.return_value.__enter__.return_value = "/synthetic"
            row = handshake.probe("opencode")
            self.assertEqual(calls.call_count, 2)
            self.assertEqual(calls.call_args_list[0].args[2:], ("--version", None))
            name, payload = calls.call_args.args[2:]
            self.assertEqual(name, "acp")
            self.assertEqual(len(payload.splitlines()), 1)
            self.assertEqual(json.loads(payload)["method"], "initialize")
            self.assertEqual(row["model_calls"], 0)
            for key in ("login", "model", "work_e2e", "user_trial"):
                self.assertEqual(row[key], "untested")
            self.assertNotIn("private", json.dumps(row))
            return row

    def test_timeout_no_retry(self):
        self.assertEqual(self.simulate(TimeoutError("private"))["reason"], "timeout")
        self.assertEqual(self.simulate(None)["binary"], "eof_before_initialize_reply")

    def test_reply_does_not_imply_login(self):
        msg = dict(jsonrpc="2.0", id=1, result=dict(protocolVersion=1, extra="private",
                   agentInfo=dict(name="OpenCode", version="1.19.6")))
        self.assertEqual(self.simulate(json.dumps(msg))["binary"], "initialize_reply")
        for change in (dict(id=True), dict(id=2), dict(error={}), dict(method="request")):
            self.assertEqual(self.simulate(json.dumps({**msg, **change}))["binary"],
                             "unverified_reply")
        msg["result"]["agentInfo"]["version"] = "other"
        self.assertEqual(self.simulate(json.dumps(msg))["binary"], "unverified_reply")

    def test_codex_version(self):
        msg = b'{"id":1,"result":{"userAgent":"work-a8/0.180.0 (fixture)"}}'
        self.assertTrue(handshake.verified("codex", msg, "0.180.0"))
        self.assertFalse(handshake.verified("codex", msg, "0.18"))

    def test_matrix(self):
        lines = ["A8-REPLAY " + json.dumps(dict(client=c, lost=l))
                 for c in ("opencode", "kimi-code") for l in (True, False)]
        self.assertEqual(len(offline.extract(lines)), 4)
        for invalid in ([], lines[:3], lines + lines, lines[:3] + lines[:1]):
            with self.assertRaises(ValueError):
                offline.extract(invalid)
