"""New feature intake across the plan, local ownership record and trusted GitHub checks."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from flow.features import dispatch
from flow.features.catalog import catalog, read
from flow.features.plan import plan
from issues import claim, verify_pr

BASE = "b" * 40
KEY = "CHAT-001"
LINE = KEY + "@901=core/src/chat/"
BRANCH = "feature/901-open"
TOOLS = Path(__file__).resolve().parent


def issue(n=901, key=KEY, state="ready"):
    return dict(number=n, state="open", body=f"Work-Feature: {key}\r\n\r\n## 目标",
                labels=[{"name": "status:" + state}, {"name": "type:delivery"}],
                issue_dependencies_summary={"blocked_by": 0})


class Dispatch(unittest.TestCase):
    def setUp(self):
        self.cards = catalog()
        self.task = dict(branch=BRANCH, base=BASE, issue=901, scope=["core/src/chat/"])
        self.task["feature_plan"] = dispatch.ticket(BASE, KEY, 901, self.task["scope"])

    def test_batch_is_read_only_and_uses_actual_scope(self):
        lines = [LINE, "PROJECT-003@902=core/src/project/", "FILES-001@903=core/src/materials/"]
        def get(n):
            return issue(n, lines[n - 901].split("@")[0])
        with patch.object(dispatch, "baseline", return_value=BASE), \
                patch.object(dispatch, "open_prs", return_value={}), \
                patch.object(dispatch, "related", return_value=[66]), \
                patch("issues.live", side_effect=get), patch("issues.transition", side_effect=AssertionError):
            data = plan(self.cards, lines, [], dispatching=True)
            self.assertEqual(self.task["feature_plan"], data["tickets"][KEY+"@901"])
            self.assertEqual(3, len(data["tickets"]))
            self.assertIn("T6", data["shared"])
            self.assertEqual([66], data["related"][KEY])
        for path in ["core/src/chat", "core/src/CHAT/", "core/src/project/"]:
            self.assertNotEqual(self.task["feature_plan"], dispatch.ticket(BASE, KEY, 901, [path]))

    def test_missing_conflicting_or_unavailable_plans_do_not_issue_tickets(self):
        for bad in ([], ["CHAT-001=core/"], ["CHAT-001@901=core/src/project/"], [LINE, "CHAT-002@901=ui/"],
                    [LINE, "CHAT-002@902=CORE/src/chat/test.rs"]):
            with self.subTest(bad=bad), self.assertRaises(ValueError), patch("issues.live", side_effect=AssertionError):
                plan(self.cards, bad, [], dispatching=True)
        with patch.object(dispatch, "baseline", return_value=BASE), \
                patch.object(dispatch, "open_prs", return_value={}), \
                patch.object(dispatch, "related", return_value=[]):
            for bad in (issue(key="BOT-002"), issue(state="in-progress"),
                        dict(issue(), issue_dependencies_summary={"blocked_by": 1})):
                with self.subTest(bad=bad), patch("issues.live", return_value=bad), self.assertRaises(ValueError):
                    plan(self.cards, [LINE], [], dispatching=True)

    def test_live_binding_required_before_label_change_and_at_review(self):
        task = self.task
        pr = dict(head=dict(ref=BRANCH), base=dict(ref="main"), body="Refs #901", title="feature", draft=True)
        with patch("issues.transition") as change:
            for body in ("", "Work-Feature: BOT-001", "  Work-Feature: CHAT-001",
                         "Work-Feature: CHAT-001\nWork-Feature: CHAT-001", "~~~\nWork-Feature: CHAT-001\n~~~"):
                with self.subTest(body=body), patch("issues.live", return_value=dict(issue(), body=body)), \
                        self.assertRaises(SystemExit):
                    claim(901, task)
                with patch("issues.live", return_value=dict(issue(state="in-review"), body=body)), \
                        self.assertRaises(SystemExit):
                    verify_pr(pr, task)
            change.assert_not_called()
            with patch("issues.live", return_value=issue()), patch.object(dispatch, "baseline", return_value=BASE), \
                    patch.object(dispatch, "open_prs", return_value={}):
                claim(901, task)
                change.assert_called_once()
            with patch("issues.live", return_value=issue(state="in-review")):
                verify_pr(pr, task)

    def test_existing_pr_or_changed_base_never_claim(self):
        for branches, current in (({BRANCH: [{}]}, BASE), ({}, "c"*40)):
            with self.subTest(base=current), patch("issues.live", return_value=issue()), \
                    patch.object(dispatch, "baseline", return_value=current), \
                    patch.object(dispatch, "open_prs", return_value=branches), \
                    patch("issues.transition", side_effect=AssertionError), self.assertRaises(SystemExit):
                claim(901, self.task)

    def test_issue_discovery_is_bounded_and_fail_closed(self):
        url = "https://api.github.com/repos/wht981/work"
        data = dict(incomplete_results=False, total_count=1, items=[dict(number=900, repository_url=url)])
        with patch.object(dispatch, "run", return_value=json.dumps(data).encode()) as search:
            self.assertEqual([66, 900], dispatch.related(KEY, [66]))
            self.assertIn("CHAT-001", search.call_args.args[-1])
        for bad in (dict(data, incomplete_results=True), dict(data, total_count=2)):
            with patch.object(dispatch, "run", return_value=json.dumps(bad).encode()), self.assertRaises(ValueError):
                dispatch.related(KEY, [])

    def test_derived_task_links_do_not_change_user_acceptance(self):
        from flow.features.impact import task_links
        from flow.features.receipts import spec
        before = spec(self.cards[KEY])
        linked = task_links(self.cards, [self.task, self.task, {"issue": 66}])
        self.assertEqual(1, linked[KEY]["issues"].count(901))
        self.assertNotIn(901, self.cards[KEY]["issues"])
        self.assertEqual(before, spec(linked[KEY]))
        with self.assertRaises(ValueError):
            task_links(self.cards, [dict(self.task, issue=902)])


class Worktree(unittest.TestCase):
    def run_in(self, *args, error=None):
        p = subprocess.run(args, cwd=self.repo, env=self.env, stdout=subprocess.PIPE,
                           stderr=subprocess.STDOUT, text=True, timeout=30)
        if error is None:
            self.assertEqual(p.returncode, 0, p.stdout)
        else:
            self.assertNotEqual(p.returncode, 0, p.stdout)
            self.assertIn(error, p.stdout)
        return p.stdout.strip()

    def git(self, *args):
        return self.run_in("git", *args)

    def tool(self, *args, **kw):
        return self.run_in(sys.executable, "-EsB", TOOLS/"lifecycle.py", *args, **kw)

    def setUp(self):
        from flow.features.catalog import AREAS, MAP
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name).resolve()
        self.env = {k: v for k, v in os.environ.items()
                    if not k.startswith(("GIT_", "CODEX_", "WORK_", "GH_"))}
        self.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", HOME=tmp.name,
                        GIT_AUTHOR_NAME="Fixture", GIT_AUTHOR_EMAIL="dev@example.invalid",
                        GIT_COMMITTER_NAME="Fixture", GIT_COMMITTER_EMAIL="dev@example.invalid")
        self.git("init", "-qb", "main")
        for path in [MAP, "design/features/README.md", *(f"design/features/{a}.md" for a in AREAS)]:
            file = self.repo / path
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(read(path))
        self.commit("legacy")
        self.old = self.git("rev-parse", "HEAD")
        (self.repo / "tools/git_guard/flow/features").mkdir(parents=True)
        (self.repo / "tools/git_guard/flow/features/dispatch.py").write_text("raise AssertionError()")
        self.commit("rollout")
        self.base = self.git("rev-parse", "HEAD")
        self.git("switch", "-qc", BRANCH)
        self.task = self.repo / ("engineering/tasks/" + BRANCH + ".json")
        self.file = self.repo / "core/src/chat/case.txt"
        self.path = "core/src/chat/"
        self.start = ["start", "--offline", "--owner", "dev", "--goal", "Open chat",
                      "--acceptance", "Reopen same chat", "--scope", self.path]
        self.binding = ["--feature-plan", dispatch.ticket(self.base, KEY, 901, [self.path])]
        self.finish = ["finish", "--evidence", "scenario A", "--risks", "offline", "--next", "review"]
        self.check = ["--feature-check", KEY+"=core/src/chat/case.txt | 重新打开原对话，标题与草稿一致"]

    def commit(self, msg):
        self.git("add", "--all")
        self.git("commit", "-qm", "feat: "+msg+"\n\nRefs #901")

    def validate(self, **kw):
        # Like CI, only trust the installed scripts. The fixture's dispatch.py cannot run.
        return self.run_in(sys.executable, "-EsB", "-c",
                           "import sys; sys.path.insert(0,sys.argv[1]); from lifecycle import validate;"
                           "validate(sys.argv[2], 'main', 'HEAD', set())", str(TOOLS), BRANCH, **kw)

    def test_preflight_is_mandatory_and_pinned(self):
        self.tool(*self.start, error="--feature-plan")
        for ticket in (dispatch.ticket(self.old, KEY, 901, [self.path]),
                       dispatch.ticket(self.base, KEY, 901, ["core/src/project/"]),
                       dispatch.ticket(self.base, KEY, 902, [self.path])):
            self.tool(*self.start, "--feature-plan", ticket, error="预检")
        fake = dispatch.ticket(self.base, "CHAT-999", 901, [self.path])
        self.tool(*self.start, "--feature-plan", fake, error="不存在")
        self.assertFalse(self.task.exists())

    def test_final_diff_and_immutable_check(self):
        self.tool(*self.start, *self.binding)
        self.file.parent.mkdir(parents=True)
        self.file.write_text("test one")
        self.tool(*self.finish, error="复验")
        self.tool(*self.finish, "--feature-check", KEY+"=core/src/chat/case.txt | 实际复跑步骤和结果", error="复验")
        self.tool(*self.finish, "--feature-check", "BOT-001=core/src/chat/case.txt | 重新打开结果不变", error="复验")
        self.tool(*self.finish, "--feature-check", KEY+"=core/src/chat/missing | 重新打开原对话，标题与草稿一致",
                  error="复验文件缺失")
        self.assertEqual("active", json.loads(self.task.read_text())["status"])
        self.tool(*self.finish, *self.check)
        record = json.loads(self.task.read_text())
        self.assertIn(KEY, record["feature_impact"]["features"])
        self.commit("first")
        self.validate()
        self.file.write_text("test two")
        self.validate()  # No reliance on uncommitted changes.
        self.commit("changed")
        self.validate(error="复跑")
        self.tool(*self.finish, *self.check)
        self.commit("checked")
        self.validate()
        self.git("switch", "-q", "main")
        self.git("merge", "--ff-only", BRANCH)
        self.assertIn(KEY, json.loads(self.tool("features", "list", "--issue", "901", "--json"))["items"])

    def test_exempt_tasks_and_prior_base(self):
        from flow.features.delivery import check
        for kind in ("refactor", "chore", "docs", "ci", "test"):
            self.assertIsNone(check(dict(branch=kind+"/902-small"), "unused", starting=True))
        self.git("switch", "-qc", "feature/902-old", self.old)
        self.tool(*self.start, error="最新 main")
        self.git("switch", "-qc", "docs/903-small", "main")
        self.tool(*self.start)
        self.tool(*self.finish)
        row = json.loads((self.repo / "engineering/tasks/docs/903-small.json").read_text())
        self.assertFalse(any(k.startswith("feature_") for k in row))


    def legacy_record(self):
        self.task.parent.mkdir(parents=True, exist_ok=True)
        self.task.write_text(json.dumps(dict(branch=BRANCH, issue=901, base=self.old, status="ready",
                                             owner="dev", goal="task", acceptance="check", evidence="ran",
                                             risks="offline", next="review", scope=[self.path], depends=[])))
        self.commit("task")

    def test_existing_task_survives_sync_but_new_task_cannot_backdate(self):
        self.legacy_record()
        self.validate(error="旧基线")
        self.git("switch", "-q", "main")
        # A separate old task was actually introduced before the rollout.
        self.git("switch", "-qc", "feature/904-before", self.old)
        self.task = self.repo / "engineering/tasks/feature/904-before.json"
        self.task.parent.mkdir(parents=True, exist_ok=True)
        self.task.write_text(json.dumps(dict(branch="feature/904-before", issue=904, base=self.old, status="ready",
                                             owner="dev", goal="task", acceptance="check", evidence="ran",
                                             risks="offline", next="review", scope=[self.path], depends=[])))
        self.commit("prior")
        self.git("merge", "-q", "--no-edit", "main")
        self.run_in(sys.executable, "-EsB", "-c",
                    "import sys; sys.path.insert(0,sys.argv[1]); from lifecycle import validate;"
                    "validate('feature/904-before', 'main', 'HEAD', set())", str(TOOLS))

    def test_wrong_area_and_outdated_check_not_accepted(self):
        key = "PROJECT-001"
        self.tool(*self.start, "--feature-plan", dispatch.ticket(self.base, key, 901, [self.path]))
        self.file.parent.mkdir(parents=True)
        self.file.write_text("test one")
        self.tool(*self.finish, "--feature-check", key+"=core/src/chat/case.txt | 重新打开原对话，标题与草稿一致",
                  error="已登记模块不匹配")

    def test_changed_evidence_is_not_carried_forward(self):
        self.tool(*self.start, *self.binding)
        self.file.parent.mkdir(parents=True)
        self.file.write_text("check")
        self.tool(*self.finish, *self.check)
        record = json.loads(self.task.read_text())
        record["evidence"] = "different results"
        self.task.write_text(json.dumps(record))
        self.commit("edited")
        self.validate(error="复跑")
