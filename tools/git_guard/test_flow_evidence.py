from argparse import Namespace
import copy
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from flow import evidence as ev
from flow import permit

BRANCH = "feature/151-acp-transport"
PIN = dict(branch=BRANCH, issue=151, main="b"*40, policy="b"*40, head="a"*40, tree="c"*40, clean=True)


class Evidence(unittest.TestCase):
    def test_detached_local_results_never_promoted(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(ev, "receipt_path",
                side_effect=lambda branch, name: Path(tmp) / name):
            def state(**delta):
                return ev.observations({**PIN, **delta})["quality"]["state"]
            self.assertEqual(state(), "unknown")
            with patch.object(ev, "pin", return_value=PIN), patch.object(ev.subprocess, "run") as run:
                run.return_value.returncode = 0
                self.assertEqual(ev.measure("quality"), 0)
                self.assertEqual(state(), "pass")
                for k in ("branch", "main", "head", "policy", "tree", "clean"):
                    self.assertEqual(state(**{k: False}), "stale")
                run.return_value.returncode = 1
                self.assertEqual(ev.measure("quality"), 1)
                self.assertEqual(state(), "failed")
            with patch.object(ev, "pin", side_effect=[PIN, dict(PIN, clean=False)]), \
                 patch.object(ev.subprocess, "run") as run:
                run.return_value.returncode = 0
                with self.assertRaises(SystemExit):
                    ev.measure("quality")
                self.assertEqual(state(), "stale")
            (Path(tmp)/"quality").write_text("not a result")
            self.assertEqual(state(), "unknown")

    def test_remote_source_and_stale(self):
        def source(sha, name):
            return dict(ref=name, sha=sha, repo=dict(full_name=ev.REPO))
        pr = dict(number=11, head=source(PIN["head"], BRANCH), base=source(PIN["main"], "main"),
                  state="open", draft=True, html_url="pr")
        check = dict(name="work-git-policy", head_sha=PIN["head"], app=dict(id=15368),
                     status="completed", conclusion="success", check_suite=dict(id=18))
        run = dict(id=99, pull_requests=[pr], check_suite_id=18, status="completed",
                   conclusion="success", html_url="run")
        replies = [[pr], {"object": dict(sha=PIN["main"])}, dict(total_count=1, check_runs=[check]),
                   dict(total_count=1, workflow_runs=[run])]
        def ci(**kwargs):
            with patch.object(ev, "api", side_effect=copy.deepcopy(replies)):
                return ev.remote({**PIN, **kwargs})["ci"]
        self.assertEqual(ci(), "pass")
        self.assertEqual(ci(clean=False), "stale")
        self.assertEqual(ci(main="d"*40), "stale")
        self.assertEqual(ci(head="d"*40), "stale")
        check["app"]["id"] = 7
        self.assertEqual(ci(), "unknown")
        check["app"]["id"] = 15368
        run["check_suite_id"] = 19
        self.assertEqual(ci(), "unknown")
        run["conclusion"] = "failure"
        self.assertEqual(ci(), "failed")
        with patch.object(ev, "api", side_effect=OSError()):
            self.assertEqual(ev.remote(PIN)["ci"], "unknown")

    def test_relay_stale_and_unknown(self):
        item = dict(target=BRANCH, level="block", rev=8, sha="f"*40, action="pass")
        with patch.object(ev, "relay", return_value={"2-151-a": item}), \
             patch.object(ev.subprocess, "run") as run:
            run.return_value.returncode = 1
            run.return_value.stderr = "尚未通过独立复验"
            result = ev.feedback(PIN)
            self.assertEqual(result["items"]["2-151-a"]["state"], "stale")
            self.assertEqual(result["state"], "blocked")
        with patch.object(ev, "relay", side_effect=OSError()):
            self.assertEqual(ev.feedback(PIN)["state"], "unknown")


    def test_history_and_unresolved_feedback(self):
        item = dict(target="feature/151-history", level="block", rev=7, sha="f"*40, action="pass")
        with patch.object(ev, "relay", return_value={"2-151-a": item}), \
             patch.object(ev, "archived", return_value=True), patch.object(ev.subprocess, "run") as run:
            run.return_value.returncode = 0
            run.return_value.stdout = f'Work-Relay: #151 {PIN["head"]} clear'
            data = dict(PIN, status="ready", tests={}, github=dict(ci="unknown"))
            def actor():
                data["relay"] = ev.feedback(PIN)
                return ev.next_actor(data)
            self.assertIn("集成方", actor())
            item.update(target=BRANCH, level="note", sha=PIN["head"])
            for action in ("reject", "defer", "fixed"):
                item.update(action=action)
                self.assertIn("原提出方", actor())
            item.update(action="decision")
            self.assertIn("协调方", actor())


class Permission(unittest.TestCase):
    def setUp(self):
        self.entries = {}
        self.scope = dict(issue=151, branch=BRANCH, head=PIN["head"], main=PIN["main"],
                          owner="author", action="draft", upstream=PIN["head"], depends=[], route="worker")
        permit.apply(self.entries, "record", "id", self.scope, 100, 200, "user-message-123")

    def test_capture_enforces_baseline_and_executable_issue(self):
        args = Namespace(issue=151, branch=BRANCH, base=PIN["main"], head=PIN["head"], action="push")
        data = {"routes": {"151": dict(thread="worker", branch=BRANCH)}}
        task = dict(self.scope, base=args.base, depends=["d"*40])
        item = dict(number=151, labels=[dict(name="status:in-review")], state="open",
                    issue_dependencies_summary=dict(blocked_by=0), updated_at="v1")
        refs = f"{args.base}\trefs/heads/main\n".encode()
        with patch.object(permit, "value", side_effect=lambda *cmd: args.base if cmd[0] != "remote"
                          else f"https://github.com/{ev.REPO}.git"), \
             patch.object(permit, "ancestor", return_value=True), \
             patch.object(permit, "policy", return_value=args.base), \
             patch.object(permit.relay, "head", return_value=args.head), \
             patch.object(permit, "load_record", return_value=task), patch.object(permit, "schema"), \
             patch.object(permit, "clean_tree"), patch.object(permit, "run", return_value=refs), \
             patch("lifecycle.ancestor", side_effect=lambda parent, child: parent == args.base), \
             patch.object(permit, "api") as api:
            with self.assertRaisesRegex(SystemExit, "依赖"):
                permit.capture(args, data)
            api.assert_not_called()
            task["depends"] = []
            for bad in (dict(item, pull_request={}), dict(item, labels=item["labels"]+[dict(name="type:epic")])):
                api.return_value = bad
                with self.assertRaises(SystemExit):
                    permit.capture(args, data)
            api.side_effect = [item, {"object": {"sha": args.base}}, []]
            self.assertEqual(permit.capture(args, data)["action"], "push")

    def test_outside_scope_expiry_and_replay(self):
        for k in self.scope:
            with self.subTest(k=k), self.assertRaises(SystemExit):
                permit.apply(self.entries, "consume", "id", {**self.scope, k: "changed"}, 101)
        for t in (99, 200, 201):
            with self.assertRaises(SystemExit):
                permit.apply(self.entries, "consume", "id", self.scope, t)
        self.assertEqual(permit.apply(self.entries, "check", "id", self.scope, 155), "recorded")
        self.assertEqual(permit.apply(self.entries, "consume", "id", self.scope, 155), "consumed")
        with self.assertRaises(SystemExit):
            permit.apply(self.entries, "consume", "id", self.scope, 156)
        with self.assertRaises(SystemExit):
            permit.apply(self.entries, "record", "another", self.scope, 156, 200, "user-message-123")

    def test_changing_record_cannot_revive_user_message(self):
        permit.apply(self.entries, "consume", "id", self.scope, 101)
        for delta in (dict(issue_version=6), dict(head="9"*40), dict(main="9"*40)):
            with self.assertRaises(SystemExit):
                permit.apply(self.entries, "record", "new", dict(self.scope, **delta), 102,
                             200, "  USER-message-123  ")

    def test_no_implied_approval_and_revoke(self):
        with self.assertRaises(SystemExit):
            permit.apply(self.entries, "record", "no-source", self.scope, 101, 200)
        permit.apply(self.entries, "revoke", "id", None, 101)
        with self.assertRaises(SystemExit):
            permit.apply(self.entries, "consume", "id", self.scope, 102)

    def test_unbound_agent_cannot_record(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(permit.relay, "location", return_value=Path(tmp)), \
             patch.object(permit.relay, "identity", return_value="author"), \
             patch.object(permit, "value", return_value="main"):
            with self.assertRaisesRegex(SystemExit, "主规划"):
                permit.command(["record", "x", "--issue", "151", "--branch", BRANCH, "--action", "push",
                                "--head", PIN["head"], "--base", PIN["main"]])
            self.assertFalse((Path(tmp)/"permits.json").exists())
