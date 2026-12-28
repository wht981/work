import unittest
from unittest.mock import patch

from issues import association, claim, commit_message, relation, transition, verify_pr
from issue_events import handle, issue_event, update_pr
from lifecycle import no_overlap
from guard import check_path


def issue(n=42, state="in-progress", blocked=0):
    return dict(number=n, state="open", labels=[{"name": "bug"}, {"name": "status:" + state}],
                issue_dependencies_summary={"blocked_by": blocked}, repository_url="example")


class Issues(unittest.TestCase):
    def setUp(self):
        self.task = {"issue": 42, "branch": "feature/42-edit", "scope": ["ui/"]}
        self.pr = {"number": 10, "title": "feat: editor", "base": {"ref": "main"},
                   "head": {"sha": "a"*40, "ref": self.task["branch"], "repo": {"full_name": "wht981/work"}},
                   "body": "Closes #42", "state": "open", "draft": True}

    def test_number_and_duplicate_ownership(self):
        for bad in ["feature/edit", "fix/042-edit", "test/43-edit"]:
            with self.assertRaises(SystemExit):
                association(self.task, bad)
        with self.assertRaisesRegex(SystemExit, "同一工单"):
            no_overlap(self.task, [dict(self.task, branch="fix/42-next", scope=["core/"])])

    def test_assigned_scope_cannot_be_renamed_away(self):
        check_path("p0/6-a-desktop-retry", "engineering/p0/A/check")
        for branch in ("chore/6-something", "feature/14-return-to-reading-next"):
            with self.assertRaises(SystemExit):
                check_path(branch, "core/outside")

    def test_body_and_commit_references(self):
        self.assertFalse(relation("Refs #42\r\n\r\n局部", 42))
        self.assertTrue(relation("Closes #42\n最终交付", 42))
        for body in ["<!--\nCloses #42\n-->", "```\nCloses #42\n```", "    Closes #42", "Closes #5", "Fixes #42", "no link", "Refs #42\nResolves #24",
                     "Closes #42\nRefs #42", "Refs #42\nFixes wht981/work#3",
                     "Refs #42\nclose https://github.com/wht981/work/issues/12"]:
            with self.assertRaises(SystemExit):
                relation(body, 42)
        with self.assertRaises(SystemExit):
            commit_message("feat: unsigned", 42)

    @patch("issues.api")
    def test_reject_closed_pr_or_blocked(self, api):
        for invalid in [dict(issue(), state="closed"), dict(issue(), pull_request={}),
                        issue(blocked=1), issue(state="deferred"), issue(state="ready")]:
            api.return_value = invalid
            with self.assertRaises(SystemExit):
                verify_pr(self.pr, self.task)
        api.return_value = issue()
        self.assertTrue(verify_pr(self.pr, self.task))

    @patch("issues.api")
    def test_claim_preserves_type_and_cannot_claim_twice(self, api):
        api.side_effect = [issue(state="ready"), [], None, issue(), issue()]
        claim(42)
        self.assertEqual(api.call_args_list[1].args[1]["labels"], ["status:in-progress"])
        self.assertEqual(api.call_args_list[1].args[2], "POST")
        self.assertEqual(api.call_args_list[2].args[0], "issues/42/labels/status%3Aready")
        with self.assertRaises(SystemExit):
            claim(42)
        with self.assertRaises(SystemExit):
            transition(issue(), "done")

    @patch("issue_events.transition")
    @patch("issue_events.live")
    def test_review_and_partial_merge(self, live, change):
        live.return_value = issue()
        update_pr(self.pr, "b"*40)
        change.assert_not_called()
        update_pr(self.pr, "a"*40)
        change.assert_called_with(issue(), "in-review")
        self.pr.update(draft=False, body="Refs #42\nReview-Head: " + "a"*40 + "\nReview-Result: pass")
        update_pr(self.pr, "a"*40)
        change.assert_called_with(issue(), "acceptance")
        change.reset_mock()
        live.return_value = issue(state="acceptance")
        update_pr(self.pr, "a"*40, merged=True)
        change.assert_not_called()
        live.return_value = issue(state="needs-decision")
        update_pr(self.pr, "a"*40)
        change.assert_not_called()

    @patch("issue_events.api")
    @patch("issue_events.transition")
    @patch("issue_events.live")
    def test_merge_replay_preserves_review_and_later_assignments(self, live, change, api):
        event = dict(repository={"full_name": "wht981/work"}, ref="refs/heads/main", after="c"*40)
        self.pr.update(state="closed", draft=False, merged_at="2026-12-01T00:00:00Z",
                       merge_commit_sha=event["after"])
        api.return_value = [self.pr]
        for body in ("Refs #42", "Closes #42"):
            self.pr["body"] = body
            for state in ("acceptance", "in-review", "in-progress", "backlog", "ready",
                          "changes-requested", "needs-decision", "deferred", "blocked"):
                with self.subTest(body=body, state=state):
                    live.return_value = issue(state=state)
                    change.reset_mock()
                    handle(event)
                    change.assert_not_called()

        live.return_value = dict(issue(), state="closed", state_reason="completed")
        api.side_effect = [[self.pr], []]
        handle(event)
        change.assert_called_once_with(live.return_value, "done")

    @patch("issues.api")
    def test_claim_needs_explicit_replanning_after_partial_delivery(self, api):
        for state in ("acceptance", "in-review"):
            api.return_value = issue(state=state)
            with self.assertRaisesRegex(SystemExit, "不可重复领取"):
                claim(42)
        self.assertTrue(all(call.args == ("issues/42",) for call in api.call_args_list))
        api.side_effect = [issue(state="ready"), [], None, issue(), issue()]
        claim(42)

    @patch("issue_events.api")
    @patch("issue_events.transition")
    @patch("issue_events.live")
    def test_last_blocker_only(self, live, change, api):
        completed = dict(issue(), state="closed", state_reason="completed")
        live.side_effect = [completed, issue(43, "blocked", 1), issue(44, "blocked")]
        api.return_value = [issue(43), issue(44)]
        issue_event(42)
        self.assertEqual([c.args[1] for c in change.call_args_list], ["done", "ready"])
        change.assert_called_with(issue(44, "blocked"), "ready")
