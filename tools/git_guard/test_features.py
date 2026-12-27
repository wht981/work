"""Functional map. Executed by existing guard discovery, with no external services."""
import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch
from contextlib import redirect_stdout
from io import StringIO

from flow.features import command, hint, collisions
from flow.features.catalog import ROOT, VERSION, catalog, parse, validate, reference
from flow.features.impact import join


class FeatureMap(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cards = catalog()

    def test_every_reference_and_original_scenarios(self):
        audit = validate(self.cards)
        self.assertGreaterEqual(audit["scenarios"], 10)
        self.assertIn("chat.unknown", self.cards["CHAT-004"]["cases"])
        self.assertEqual("待定义", self.cards["CHAT-002"]["decision"])
        self.assertEqual([], self.cards["CHAT-002"]["tests"])
        self.assertNotIn("chat.CreateChat", audit["unmapped"])

    def test_bad_or_duplicate_declarations(self):
        raw = (ROOT / "design/features/chat.md").read_text()
        for broken in (raw + raw, raw.replace("CHAT-001", "BOT-001"),
                       raw.replace("- 禁止 ", "- 删除 ", 1), raw.replace("## CHAT-", "### CHAT-", 1)):
            with self.subTest(broken=broken[:50]), self.assertRaises(ValueError):
                parse("chat", broken)

    def test_dangling_links_and_missing_coverage(self):
        for field, bad in (("actions", ["chat.SaveBot"]), ("cases", ["chat.lost"]),
                           ("cases", ["T11"]), ("modules", ["ghost"]), ("issues", [987654]),
                           ("tests", ["../evil#test"]), ("tests", ["core/src/chat/tests.rs#missing"])):
            with self.subTest(field=field), self.assertRaises(ValueError):
                validate({**self.cards, "CHAT-001": {**self.cards["CHAT-001"], field: bad}})
        with self.assertRaises(ValueError):
            validate({key: dict(c, cases=[]) for key, c in self.cards.items()})

    def test_wrong_or_ambiguous_test(self):
        for source in ("fn real() {}", "#[test]\nfn real() {}\n#[test]\nfn real() {}"):
            with self.assertRaises(ValueError):
                reference("core/src/chat/tests.rs#real", lambda path: source)

    def test_zero_or_bounded_hint(self):
        self.assertEqual("", hint(["engineering/tasks/chore/186-feature-map.json", "design/features/"], [186]))
        self.assertEqual("", hint(["core/src/chatty/tests.rs"], []))
        self.assertIn("CHAT-004", hint(["core/src/chat/"], []))
        self.assertIn("CHAT-021", hint([], [154]))
        self.assertNotIn("SESSION-007", hint([], [26]))
        self.assertLessEqual(len(hint(["core/"], [])), 500)

    def run_json(self, *args):
        output = StringIO()
        with redirect_stdout(output):
            self.assertEqual(0, command([*args, "--json"]))
        return json.loads(output.getvalue())

    def test_query_from_user_or_module(self):
        with patch("subprocess.Popen", side_effect=AssertionError("unexpected process")), \
             patch.object(Path, "write_text", side_effect=AssertionError("unexpected write")):
            self.assertEqual(self.run_json("summary"), self.run_json("summary"))
            self.assertIn("CHAT-021", self.run_json("list", "--module", "harness")["items"])
            self.assertIn("CHAT-004", self.run_json("list", "--scope", "core/src/chat/mod.rs")["items"])
            self.assertIn("CHAT-004", self.run_json("list", "--issue", "155")["items"])
            self.assertNotIn("CHAT-002", self.run_json("list", "bot")["items"])

    def test_gaps_only_reads_local_blobs_in_installed_snapshot(self):
        original = subprocess.Popen

        def pinned(args, **kwargs):
            self.assertNotEqual("candidate", VERSION)
            self.assertEqual(["git", "cat-file", "blob"], args[:3])
            self.assertEqual(4, len(args))
            self.assertTrue(args[3].startswith(VERSION + ":"))
            self.assertEqual("1", kwargs["env"]["GIT_NO_LAZY_FETCH"])
            self.assertFalse(kwargs.get("shell"))
            return original(args, **kwargs)

        with patch("subprocess.Popen", side_effect=pinned), \
             patch.object(Path, "write_text", side_effect=AssertionError("unexpected write")):
            self.assertIn("CHAT-002", self.run_json("gaps")["items"])

    def test_common_scenarios_not_product_approval(self):
        rows = [dict(branch="feature/155-a", issue=155, scope=[]),
                dict(branch="feature/156-b", issue=156, scope=[]),
                dict(branch="chore/186-test", issue=186, scope=["design/features/"]),
                dict(branch="feature/158-bot", issue=158, scope=["core/src/coordination/"])]
        shared = collisions(self.cards, rows)
        self.assertEqual(["feature/155-a", "feature/156-b", "feature/158-bot"], shared["chat.unknown"])
        self.assertNotIn("chore/186-test", str(shared))
        focus = {"CHAT-004": self.cards["CHAT-004"]}
        self.assertEqual(shared["chat.unknown"], collisions(self.cards, rows, focus)["chat.unknown"])
        self.assertNotIn("T5", collisions(self.cards, rows, focus))

    def test_stale_or_missing_measurement_never_proves_readiness(self):
        name = "feature/155-demo"
        head, main = "a"*40, "b"*40
        row = dict(issue=155, head=head, integration="open", status="ready")
        snapshot = dict(main=main, observed="now", rows={name: row})
        data = dict(issue=155, clean=True, branch=name, head=head, policy=main, main=main,
                    tests={"records": dict(state="pass", head=head)}, relay=dict(state="clear"))
        with patch("flow.features.impact.VERSION", main):
            actual = join(self.cards, snapshot, {"feature/66-record": main}, data)
            self.assertEqual("pass", actual["current"]["tests"]["records"])
            self.assertNotIn(name, actual["mainRecords"])
            self.assertEqual("unknown", actual["human"])
            for change in (dict(clean=False), dict(head="c"*40), dict(main="c"*40),
                           dict(policy="c"*40), dict(tests={"records": dict(state="pass", head="c"*40)})):
                with self.subTest(change=change):
                    result = join(self.cards, snapshot, {}, {**data, **change})
                    self.assertEqual("stale", result["current"]["tests"]["records"])
            self.assertIsNone(join(self.cards, snapshot, {})["current"])


    def test_eight_domains_show_omissions_without_implying_delivery(self):
        audit = validate(self.cards)
        self.assertEqual(8, audit["domains"])
        for area in ("project", "files", "delivery", "execution", "harness", "coordination", "events"):
            self.assertIn(area.upper() + "-001", self.run_json("list", area)["items"])
        remaining = {key: c for key, c in self.cards.items() if key != "PROJECT-001"}
        self.assertIn("project.CreateProject", validate(remaining)["unmapped"])
        self.assertIn("DELIVERY-002", self.run_json("list", "--scope", "contracts/src/api/delivery.rs")["items"])
        self.assertIn("PROJECT-005", self.run_json("list", "--issue", "162")["items"])
        self.assertIn("FILES-004", self.run_json("list", "--module", "materials")["items"])
        self.assertEqual({}, self.run_json("list", "--scope", "core/src/projecting/")["items"])
        self.assertEqual("", hint(["engineering/decisions/"], []))
        self.assertLessEqual(len(hint(["."], [])), 500)

    def test_undeclared_area_must_not_be_ignored(self):
        with patch.object(Path, "glob", return_value=[Path("dangling.md")]), self.assertRaises(ValueError):
            catalog()

    def test_one_sided_actions_are_visible_but_not_valid_pointers(self):
        from flow.features.catalog import api_actions, read
        def partial(path):
            if path == "contracts/src/api/project.rs":
                return read(path).replace('CreateProject("', 'OtherAction("')
            return read(path)
        common, missing = api_actions(partial)
        self.assertIn("project.OtherAction", missing)
        self.assertIn("project.CreateProject", missing)
        self.assertFalse(common & missing)

    def test_literal_names_from_git_only(self):
        from flow import brief
        from flow.features.impact import select
        from contextlib import redirect_stderr
        names = ["docs/route-[id].md", "core/src/chat/local[2]?.rs", "docs/line\nbreak"]
        with patch("flow.features.current", return_value=([], [], names)):
            self.assertIn("CHAT-004", self.run_json("current")["items"])
        self.assertEqual("", hint([], [], changed=names[:1]))
        self.assertIn("CHAT-004", hint([], [], changed=names))
        row = dict(branch="feature/155-chat", issue=155, status="active", owner="dev", scope=["core/src/chat/"])
        self.assertIn("展开", brief.render([row], changed=names))
        self.assertIn("BACKEND-PLAN", brief.guide("auto", [], changed=names))
        with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
            select(self.cards, scopes=names[:1])

    def test_independent_paths_shared_case_and_conflicting_owner(self):
        from flow.features.plan import plan
        a, b = "PROJECT-003", "FILES-001"
        data = plan(self.cards, [a+"=core/src/project/", b+"=core/src/materials/"], [])
        self.assertFalse(data["conflicts"])
        self.assertEqual([b, a], data["shared"]["T6"])
        self.assertEqual([b, a], data["clearOfOverlap"])
        with patch("lifecycle.active", return_value=iter([
                dict(branch="feature/162-readiness", issue=162, status="ready", scope=["core/src/project/"]),
                dict(branch="fix/999-draft", issue=999, status="active", scope=["core/src/events/"])])):
            result = self.run_json("plan", "--line", a+"=CORE/src/project/mod.rs",
                                   "--line", a+"=core/src/projecting/", "--line", b+"@162=core/src/materials/",
                                   "--line", "EVENTS-001=core/src/events/tests.rs")["plan"]
        conflicts = {row["left"]: row for row in result["conflicts"]}
        self.assertEqual(2, result["checked"])
        self.assertEqual(1, len(conflicts[a]["paths"]))
        self.assertFalse(conflicts[a]["sameIssue"])
        self.assertTrue(conflicts[b+"@162"]["sameIssue"])
        self.assertEqual([], conflicts[b+"@162"]["paths"])
        self.assertEqual("path", result["lines"]["fix/999-draft"]["via"])
        self.assertEqual([], result["clearOfOverlap"])

    def test_plan_rejects_unknown_ids_and_ambiguous_claims(self):
        from flow.features.plan import plan
        from contextlib import redirect_stderr
        for bad in ("TASK-999=core/", "CHAT-001@0=core/", "BOT-002", "CHAT-001=.",
                    "BOT-002=../other", "BOT-002=/root", "CHAT-001=core/*", "CHAT-001=.git/index",
                    "CHAT-001=engineering/tasks/file.json"):
            with self.subTest(line=bad), redirect_stderr(StringIO()), self.assertRaises(ValueError):
                plan(self.cards, [bad], [])

    def test_git_c_does_not_inherit_calling_tree(self):
        import os
        from tempfile import TemporaryDirectory
        from dashboard.local import git
        with TemporaryDirectory() as tmp:
            target = Path(tmp).resolve()
            subprocess.run(["git", "init", "-q", str(target)], check=True,
                           env={k: v for k, v in os.environ.items() if not k.startswith("GIT_")})
            (target / "tracked").write_text("example")
            hijack = dict(GIT_DIR=str(target / "missing"), GIT_WORK_TREE=str(target / "unknown"),
                          GIT_INDEX_FILE=str(target / "another-index"), GIT_COMMON_DIR=str(target / "caller"))
            with patch.dict(os.environ, hijack):
                self.assertEqual(b"?? tracked\n", git("-C", str(target), "status", "--porcelain"))
                self.assertEqual(hijack["GIT_DIR"], os.environ["GIT_DIR"])
                with patch("subprocess.run") as child:
                    git("-C", str(target), "status")
                    env = child.call_args.kwargs["env"]
                    self.assertFalse(hijack.keys() & env.keys())
                    self.assertEqual("0", env["GIT_OPTIONAL_LOCKS"])
                    self.assertEqual("1", env["GIT_NO_LAZY_FETCH"])
                    self.assertEqual("1", env["GIT_NO_REPLACE_OBJECTS"])
                    git("status")
                    self.assertEqual(hijack["GIT_DIR"], child.call_args.kwargs["env"]["GIT_DIR"])


class FeatureEvidence(unittest.TestCase):
    name = "feature/155-chat"
    main = "c"*40
    head = "a"*40
    key = "CHAT-004"

    def setUp(self):
        self.card = catalog()[self.key]

    def test_product_and_module_index(self):
        from flow.features.catalog import guides
        self.assertIn("core/src/chat/README.md", guides(self.card))
        with self.assertRaises(ValueError):
            validate({**catalog(), self.key: dict(self.card, purpose="无对应目标")})

    def test_short_names_ignored_and_duplicates_not_counted(self):
        from flow.features.receipts import rust_outcomes
        name = b"chat::tests::archive_restore_delete_and_impact"
        target = self.card["tests"][0]
        line = b"test " + name + b" ... ok\n"
        noisy = line.replace(b"chat::", b"other::") + b"private details\n" + line
        self.assertEqual({target: "ok"}, rust_outcomes(noisy, [target]))
        self.assertEqual({target: "ambiguous"}, rust_outcomes(line + line, [target]))
        self.assertEqual({target: "FAILED"}, rust_outcomes(line.replace(b"ok", b"FAILED"), [target]))

    def test_measure_preserves_failure_and_stores_no_console_output(self):
        from flow import evidence
        from tempfile import TemporaryDirectory
        from io import BytesIO
        from types import SimpleNamespace
        pin = dict(branch=self.name, clean=True, head=self.head)
        result = SimpleNamespace(returncode=51, stdout=b"private detail\ntest chat::tests::archive_restore_delete_and_impact ... FAILED\n")
        with TemporaryDirectory() as tmp, patch.object(evidence, "pin", return_value=pin), \
                patch.object(evidence, "receipt_path", side_effect=lambda branch, name: Path(tmp)/name), \
                patch.object(evidence.subprocess, "run", return_value=result) as call, \
                patch.object(evidence.sys, "stdout", SimpleNamespace(buffer=BytesIO())):
            self.assertEqual(51, evidence.measure("records"))
            self.assertEqual(evidence.CHECKS["records"], call.call_args.args[0])
            self.assertNotIn("private", (Path(tmp)/"records").read_text())
            measured = evidence.observations(pin, named=True)["records"]
            self.assertEqual("failed", measured["state"])
            self.assertEqual(["FAILED"], list(measured["named"].values()))
            self.assertNotIn("named", evidence.observations(dict(pin, clean=False), named=True)["records"])

    def test_receipts_are_exact_and_fail_closed(self):
        import hashlib
        from tempfile import TemporaryDirectory
        from flow.features.receipts import load, product, spec
        record = dict(id=self.key, head=self.head, spec=spec(self.card), kind="human",
                      result="returned", source="trial-8")
        with TemporaryDirectory() as tmp:
            path = Path(tmp).resolve() / "input.json"
            def write(items):
                data = json.dumps(dict(format="work-feature-results/1", records=items)).encode()
                path.write_bytes(data)
                return hashlib.sha256(data).hexdigest()
            digest = write([record])
            with self.assertRaises(ValueError):
                load(path, "0"*64)
            rows = load(path, digest)
            result = product(rows, self.key, self.card, self.head)
            self.assertEqual("returned", result["human"]["state"])
            self.assertEqual("unknown", result["live"]["state"])
            self.assertEqual("unknown", product(rows, "BOT-002", self.card, self.head)["human"]["state"])
            self.assertEqual("stale", product(rows, self.key, self.card, self.main)["human"]["state"])
            self.assertEqual("stale", product(rows, self.key, dict(self.card, edge="new"), self.head)["human"]["state"])
            for bad in ([record, record], [dict(record, kind="live")], [dict(record, source="../test")]):
                with self.assertRaises(ValueError):
                    load(path, write(bad))

    def test_feedback_tracks_direction_and_old_head(self):
        from flow.features.board import feedback
        case = dict(source="feature/157-b", target=self.name, level="block", sha=self.head, action="pass")
        rows = {self.name: dict(head=self.main, integration="open")}
        self.assertEqual({}, feedback({"key": case}, rows, {}, {99}))
        self.assertEqual("stale", feedback({"key": case}, rows, {}, {155})["key"]["state"])
        rows[self.name]["head"] = self.head
        self.assertEqual("pass", feedback({"key": case}, rows, {}, {157})["key"]["state"])
        rows[self.name]["integration"] = "squash"
        self.assertEqual("historical", feedback({"key": case}, rows, {self.name: ()}, {155})["key"]["state"])

    def test_open_pr_must_match_head_and_base(self):
        from flow.features.github import pending
        row = dict(number=22, sha=self.head, issue=155, draft=True, base=self.main,
                   link="Refs", ci="passed", review="pass")
        with patch("flow.evidence.remote", return_value=dict(pr=22, sha=self.head, base=self.main, ci="pass")) as check:
            for other in (dict(row, sha=self.main), dict(row, base=self.head)):
                self.assertEqual("stale", pending(self.name, other, self.main, dict(head=self.head))["ci"])
            check.assert_not_called()
            self.assertEqual("pass", pending(self.name, row, self.main, dict(head=self.head))["ci"])
            check.return_value = dict(pr=23, sha=self.head, base=self.main, ci="pass")
            self.assertEqual("unknown", pending(self.name, row, self.main, dict(head=self.head))["review"])

    def test_historical_pr_no_title_inference(self):
        from flow.features.github import merged
        row = dict(number=10, state="MERGED", headRefName=self.name, baseRefName="main",
                   isCrossRepository=False, mergeCommit=dict(oid=self.main), headRefOid=self.head,
                   statusCheckRollup=[], body="Refs #155\n")
        source = dict(number=10, head=dict(ref=self.name), base=dict(ref="main"), merge_commit_sha=self.main)
        with patch("flow.features.github.sources.api", return_value=[source]) as api, \
                patch("flow.features.github.run", return_value=json.dumps(row).encode()), \
                patch("flow.features.github.blobs", return_value=[]):
            self.assertEqual("historical", merged(self.name, self.main, None)["scope"])
            with self.assertRaises(ValueError):
                merged(self.name, self.head, 10)
            api.return_value = [source, source]
            with self.assertRaises(ValueError):
                merged(self.name, self.main, None)

    def test_dashboard_never_promotes_partial_or_historical_evidence(self):
        from flow.features.board import project
        data = dict(branches={self.name: dict(issue=155, integration="open")},
                    github=dict(history={self.name: dict(issue=155, ci="passed", review="pass")},
                                issues={"155":dict(state="closed", status="done")}, open={}),
                    feedback={}, target=dict(head=self.main), mainRecords={self.name:self.main})
        data["target"]["records"] = dict(state="pass", named={self.card["tests"][0]:"ok"})
        row = project(self.key, self.card, data, {})
        self.assertEqual("incomplete", row["tests"]["state"])
        self.assertEqual("unknown", row["ci"])
        self.assertEqual("unknown", row["review"])
        self.assertEqual("unknown", row["product"]["human"]["state"])
        self.assertIn(self.name, row["pending"])

    def test_offline_no_remote_or_default_state_changes(self):
        from flow.features.board import observe
        from flow.features import board
        snapshot = dict(main=self.main, rows={}, observed="now")
        with patch.object(board, "collect", return_value=snapshot), \
                patch.object(board, "history", return_value={}), \
                patch.object(board, "git", return_value=b"main"), \
                patch.object(board, "references", return_value=({"main": (self.main, 0)}, {})), \
                patch.object(board.sources, "relay", side_effect=ValueError), \
                patch.object(board.github, "fetch", side_effect=AssertionError("unexpected network")):
            result = observe({self.key: self.card})
            self.assertEqual("unknown", result["relaySource"])
            self.assertEqual(["offline"], result["github"]["missing"])
            with self.assertRaises(ValueError):
                observe({self.key: self.card}, at=self.name)
