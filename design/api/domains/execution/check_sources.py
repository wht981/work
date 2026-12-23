"""Optional pinned-source comparison. No execution of peer files or lazy fetch."""
import os
import re
import subprocess
import unittest

from test_execution import EXPECTED

CHAT = "9ab0a44ac8db72c582817d863c88cae1ae0a1e90"
CORE = "aee9452f84f7c0d8e9968096660c258853b4c0bc"
DESIGN = "9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0"


def source(sha, path):
    return subprocess.check_output(
        ["git", "--no-replace-objects", "show", sha + ":" + path],
        env=dict(os.environ, GIT_ALLOW_PROTOCOL="", GIT_NO_LAZY_FETCH="1"),
        text=True,
    )


class Sources(unittest.TestCase):
    def test_ten_rows_and_counts(self):
        data = source(CHAT, "engineering/p0/D/collab/chat.js")
        matches = re.findall(
            r"id:'chat\.([\w-]+)'[^{}]+expect:\{sends:(\d+),reads:(\d+),result:'(\w+(?:-\w+)*)'\}",
            data,
        )
        self.assertEqual(len(matches), 10)
        self.assertEqual({k: (int(s), int(q), status) for k, s, q, status in matches}, EXPECTED)

        table = source(DESIGN, "design/api/v0.1/SCENARIOS.md")
        rows = [line.strip("|").split(" | ") for line in table.splitlines() if line.startswith("| chat.")]
        self.assertEqual(len(rows), 10)
        self.assertEqual({r[0].strip()[5:]: (int(r[6]), int(r[7]), r[8]) for r in rows}, EXPECTED)
        for row in rows:
            self.assertEqual([v.strip() for v in row[-2:]], ["—", "—"])

    def test_local_v1_and_simulation_anchors(self):
        api = source(CORE, "contracts/API.md").split("## 数据结构")[0]
        commands = re.findall(r"^\| .(\w+). \|", api, re.M)
        self.assertCountEqual(commands, ["read", "save", "finish", "select_report"])
        boundary = source(CORE, "core/src/boundary.rs")
        for name in ("no_grant_and_manual_report_never_reach_service", "invalidated_before_dispatch",
                     "once_only_and_single_writer", "no_lookup_without_live_read_scope",
                     "lost_receipt_reopens_unknown_and_only_reads_original_attempt",
                     "failed_acquire_is_final_and_releases_writer_only_for_fresh_grant"):
            self.assertIn("fn " + name + "(", boundary)
        execution = source(CORE, "core/src/execution.rs")
        for marker in ("spent=1", "state='not_sent'", "self.wire.lookup(r)", "revoked=0 AND expires>?"):
            self.assertIn(marker, execution)
        adapter = source(CORE, "adapters/codex/src/lib.rs")
        self.assertIn("fn resolved_replay_and_same_process_reconnection_are_fenced(", adapter)
        self.assertIn("fn focus_is_not_a_route_and_previous_generation_cannot_approve(", adapter)
