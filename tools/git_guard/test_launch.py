"""Offline launch races across linked Git worktrees. No real threads or API calls."""
from contextlib import redirect_stdout
from io import StringIO
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from flow import launch
import lifecycle
import issues

P = "11111111-1111-1111-1111-111111111111"
Q = P.replace("1", "2")
W = P.replace("1", "3")
A = "chore/501-first"
B = "test/502-second"
C = "fix/503-third"
HERE = Path(__file__).resolve().parent


def ready(n):
    return dict(number=n, state="open", labels=[dict(name="status:ready"), dict(name="type:infra")],
                issue_dependencies_summary=dict(blocked_by=0), body="")


class Launch(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        env = {k: v for k, v in os.environ.items()
               if not k.startswith("GIT_") and k not in ("WORK_KIMI_ID", "CODEX_THREAD_ID")}
        env.update(CODEX_THREAD_ID=P, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
        patcher = patch.dict(os.environ, env, clear=True)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.root)
        self.git("init", "-q", "-b", "main")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "commit", "--allow-empty", "-qm", "base")
        self.base = self.git("rev-parse", "HEAD")
        self.git("update-ref", "refs/remotes/origin/main", self.base)
        for target, data in [("flow.launch.live", ready), ("issues.live", ready),
                             ("flow.features.dispatch.baseline", lambda: self.base),
                             ("flow.features.dispatch.open_prs", lambda: {})]:
            mock = patch(target, data)
            mock.start()
            self.addCleanup(mock.stop)
        self.change = patch("issues.transition")
        self.transition = self.change.start()
        self.addCleanup(self.change.stop)

    @staticmethod
    def git(*args):
        return subprocess.check_output(["git", *args], text=True).strip()

    def slot(self):
        slots = launch.reserve([A, B], self.base)
        return slots["501"]["token"]

    def test_overlap_two_processes_no_partial_batch(self):
        self.git("worktree", "add", "-q", "--detach", "other", self.base)
        code = """
import os, sys
sys.path.insert(0,sys.argv[1])
from flow import launch
from flow.features import dispatch
launch.live=lambda n: dict(number=n,state='open',labels=[dict(name='status:ready')],
                            issue_dependencies_summary=dict(blocked_by=0))
dispatch.baseline=lambda:sys.argv[2]
dispatch.open_prs=lambda:{}
print("ready",flush=True)
input()
launch.reserve(sys.argv[3:],sys.argv[2])
"""
        children = []
        for directory, who, batch in [(".", P, [A, B]), ("other", Q, [B, C])]:
            p = subprocess.Popen([sys.executable, "-EsB", "-c", code, str(HERE), self.base, *batch],
                                 cwd=directory, env=dict(os.environ, CODEX_THREAD_ID=who),
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                 text=True)
            children.append(p)
        for p in children:
            self.assertEqual(p.stdout.readline().strip(), "ready")
        for p in children:
            p.stdin.write("go\n")
            p.stdin.flush()
        logs = [p.communicate(timeout=15)[1] for p in children]
        self.assertEqual(sorted(p.returncode for p in children), [0, 1], logs)
        self.assertIn("已有派工预留", "".join(logs))
        winner = children[0].returncode == 0
        self.assertEqual(set(launch.load()), {"501", "502"} if winner else {"502", "503"})

    def test_lost_response_and_generation(self):
        token = self.slot()
        with self.assertRaises(SystemExit):
            launch.unreserved({501})
        launch.unreserved({504})
        launch.change("begin", 501, token)
        with patch.dict(os.environ, CODEX_THREAD_ID=Q), self.assertRaises(SystemExit):
            launch.change("bind", 501, token, thread=W)
        with self.assertRaises(SystemExit):
            launch.change("begin", 501, token)
        with self.assertRaises(SystemExit):
            launch.change("cancel", 501, token)
        launch.change("cancel", 501, token, confirmed=True)
        self.assertNotEqual(token, launch.reserve([A], self.base)["501"]["token"])
        with self.assertRaises(SystemExit):
            launch.change("begin", 501, token)

    def start(self, *args):
        argv = ["lifecycle", "start", "--scope", "example/", "--goal", "example",
                "--acceptance", "example", "--owner", "example", *args]
        with patch.object(sys, "argv", argv), redirect_stdout(StringIO()):
            lifecycle.main()

    def test_binding_before_claim_and_offline_resume(self):
        token = self.slot()
        launch.change("begin", 501, token)
        self.git("checkout", "-qb", A)
        with self.assertRaises(SystemExit):
            self.start()
        launch.change("bind", 501, token, thread=W)
        with self.assertRaises(SystemExit):
            self.start("--offline")
        self.transition.assert_not_called()
        os.environ["CODEX_THREAD_ID"] = W
        for replacement in [dict(branch="fix/501-other"), dict(base="c"*40)]:
            with self.assertRaises(SystemExit):
                launch.check(501, dict({"branch": A, "base": self.base}, **replacement))
        self.start("--offline")
        with patch.dict(os.environ, CODEX_THREAD_ID=Q), self.assertRaises(SystemExit):
            issues.resume_claim(501)
        self.transition.assert_not_called()
        issues.resume_claim(501)
        self.transition.assert_called_once()
        self.assertNotIn("501", launch.load())
        with self.assertRaises(SystemExit):
            launch.reserve([A], self.base)

    def test_failed_claim_and_retry_same_bound_thread(self):
        token = self.slot()
        launch.change("begin", 501, token)
        launch.change("bind", 501, token, thread=W)
        self.git("checkout", "-qb", A)
        os.environ["CODEX_THREAD_ID"] = W
        with patch("issues.transition", side_effect=SystemExit), self.assertRaises(SystemExit):
            self.start()
        self.assertEqual(launch.load()["501"]["state"], "bound")
        self.start()
        self.assertEqual(set(launch.load()), {"502"})

    def test_missing_or_invalid_state(self):
        self.slot()
        file = launch.path()
        file.write_text("{")
        with self.assertRaises(SystemExit):
            launch.load()
        file.unlink()
        with self.assertRaises(SystemExit):
            launch.load()

    def test_existing_checkout_and_no_reservation(self):
        self.git("checkout", "-qb", A)
        with self.assertRaises(SystemExit):
            self.slot()
        self.start()
        self.transition.assert_called_once()
        self.assertFalse(launch.path().exists())

    def test_only_planner_can_read_token_and_bind_once(self):
        token = self.slot()
        with patch.dict(os.environ, CODEX_THREAD_ID=Q), redirect_stdout(StringIO()) as io:
            launch.command(["show", "501"])
            status = json.loads(io.getvalue())["501"]
            self.assertNotIn("token", status)
            self.assertEqual(status["state"], "reserved")
        launch.change("begin", 501, token)
        with self.assertRaises(SystemExit):
            launch.change("bind", 501, token, thread=P)
        launch.change("bind", 501, token, thread=W)
        with self.assertRaises(SystemExit):
            launch.change("bind", 501, token, thread=Q)
        with self.assertRaises(SystemExit):
            launch.change("cancel", 501, token, confirmed=True)

    def test_dispatch_sees_reservation_and_rejects_open_pr(self):
        from flow.features.dispatch import prepare
        with patch("flow.features.dispatch.open_prs", return_value={A: []}):
            with self.assertRaises(ValueError):
                self.slot()
        self.assertFalse(launch.path().exists())
        self.slot()
        data = dict(conflicts=[], lines={"CHAT-007@501": dict(issue=501)})
        with patch("flow.features.dispatch.select", return_value=[]):
            with self.assertRaisesRegex(ValueError, "已有派工预留"):
                prepare({}, data, ["CHAT-007@501=example/"])

    def test_main_drift_and_kimi(self):
        token = self.slot()
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "commit", "--allow-empty", "-qm", "advance")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        with self.assertRaises(SystemExit):
            launch.change("begin", 501, token)
        self.assertEqual(launch.load()["501"]["state"], "reserved")
        self.git("update-ref", "refs/heads/main", self.base)
        self.git("update-ref", "refs/remotes/origin/main", self.base)
        launch.change("begin", 501, token)
        worker = "kimi:" + "a"*64
        launch.change("bind", 501, token, thread=worker)
        with patch.dict(os.environ, CODEX_THREAD_ID="", WORK_KIMI_ID=worker):
            launch.check(501, dict(branch=A, base=self.base))

    def test_consumed_worker_cannot_take_another_slot(self):
        token = self.slot()
        second = launch.load()["502"]["token"]
        launch.change("begin", 501, token)
        launch.change("bind", 501, token, thread=W)
        with patch.dict(os.environ, CODEX_THREAD_ID=W):
            with self.assertRaises(SystemExit):
                launch.check(505, None)
            self.git("checkout", "-qb", A)
            self.start()
        launch.change("begin", 502, second)
        with self.assertRaisesRegex(SystemExit, "主规划或其他任务"):
            launch.change("bind", 502, second, thread=W)
        self.assertEqual(launch.load()["502"]["state"], "starting")
        launch.change("bind", 502, second, thread=Q)
        self.transition.assert_called_once()

    def test_relay_main_and_kimi_owners_block_before_binding(self):
        import relay
        token = self.slot()
        launch.change("begin", 501, token)
        kimi = "kimi:" + "a"*64
        with relay.ledger(True) as data:
            relay.bind(data, 0, None, Q)
            relay.bind(data, 503, C, kimi)
        for prior in (Q, kimi):
            with self.assertRaisesRegex(SystemExit, "主规划或其他任务"):
                launch.change("bind", 501, token, thread=prior)
        self.assertEqual(launch.load()["501"]["state"], "starting")
        launch.change("bind", 501, token, thread=W)
