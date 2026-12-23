import unittest
from lifecycle import enforce, no_overlap, schema
from quality import validate_package, validate_release
from review import verify, check_open_prs
from unittest.mock import patch
import base64
import json


class Lifecycle(unittest.TestCase):
    def setUp(self):
        self.task = dict(branch="feature/942-demo", issue=942, owner="dev", goal="save", acceptance="return",
                         base="1"*40, scope=["ui/"], depends=[], status="ready", evidence="ok",
                         risks="none", next="review")
        self.head = "2"*40

    def test_case_and_directory_conflicts(self):
        for path in ("UI/file", "ui/page/", "ui", "ui/"):
            with self.assertRaises(SystemExit):
                no_overlap(self.task, [dict(branch="fix/942-other", scope=[path])])
        no_overlap(self.task, [dict(branch="feature/942-helper", scope=["ui-kit/"])])

    def test_scope_validation(self):
        for scope in ("", ".", "./", "/", "ui/../core", "ui/*", "engineering/", "engineering/tasks/x"):
            with self.assertRaises(SystemExit):
                schema(dict(self.task, scope=[scope]), "feature/942-demo")
        with self.assertRaises(SystemExit):
            schema(dict(self.task, branch="p0/6-a-desktop"), "p0/6-a-desktop")

    def test_shared_contract_and_migration(self):
        task = dict(self.task, scope=["contracts/", "core/", "engineering/decisions/"])
        with self.assertRaises(SystemExit):
            enforce(task, ["contracts/v2.ts"], True)
        enforce(dict(task, compatibility="adaptor"), ["contracts/v2.ts",
                "engineering/decisions/0002-new-interface.md"], True)
        migration = "core/migrations/002.sql"
        with self.assertRaises(SystemExit):
            enforce(task, [migration], True)
        task.update(rollback="restore", migration_test="run tests")
        with self.assertRaises(SystemExit):
            enforce(task, [migration], True)
        enforce(task, [migration, "core/tests/restore.py"], True)

    def test_review_binding(self):
        body = f"Review-Head: {self.head}\nReview-By: peer\nReview-Result: pass\nReview-Evidence: ran checks on fixture, no regressions"
        pr = dict(head={"sha": self.head}, body=body)
        verify(pr, self.task)
        for bad in (body.replace("peer", "dev"), body.replace(self.head, "a"*40),
                    body.replace("pass", "fail"), "", body + "\nReview-By: somebody"):
            with self.assertRaises(SystemExit):
                verify(dict(pr, body=bad), self.task)

    @patch("review.github")
    def test_open_pr_priority_and_missing_record(self, api):
        pr = {"number": 4, "base": {"repo": {"id": 1}}}
        old = {"number": 2, "head": {"ref": "fix/943-form", "sha": self.head, "repo": {"id": 1}}}
        api.side_effect = [[dict(old, number=6), old], [{"filename": "core/input.py"}]]
        check_open_prs(pr, self.task)
        claim = dict(self.task, branch="fix/943-form", issue=943)
        api.side_effect = [[old], [{"filename": "engineering/tasks/fix/943-form.json"}],
                           {"content": base64.b64encode(json.dumps(claim).encode())}]
        with self.assertRaisesRegex(SystemExit, "范围冲突"):
            check_open_prs(pr, self.task)

    def test_app_and_release(self):
        validate_package({"scripts": dict.fromkeys(["test", "build", "lint", "typecheck"], "node app")})
        with self.assertRaises(SystemExit):
            validate_package({"scripts": {"test": "true"}})
        data = dict(version="1.0.1", commit=self.head, owner="release", changes="fix", checks="run",
                    artifact="app", migration="none", rollback="old", smoke="launch")
        validate_release(data)
        for bad in (dict(data, version="latest"), dict(data, rollback=""), dict(data, commit="main")):
            with self.assertRaises(SystemExit):
                validate_release(bad)


if __name__ == "__main__":
    unittest.main()
