"""Synthetic P1-F examples. Run from the task tree with python3 -B."""
import json
import unittest
from copy import deepcopy
from pathlib import Path

from example import (Book, Failure, allowed_scope, advance, add_dependency,
                     preview_project, project_link, remove_project)

API = json.loads(Path(__file__).with_name("contract.json").read_text())["exports"]
# Same ten independent endpoint pairs as #38 OBJECTS.md, with synthetic aliases.
ROWS = [
    ("38", "Chat", "hub", "related"), ("38", "Chat", "design", "assigned"),
    ("9", "Chat", "design", "related"), ("13", "Chat", "design", "related"),
    ("38", "Chat", "review", "assigned"), ("9", "Chat", "review", "assigned"),
    ("38", "Bot", "R", "assigned"), ("9", "Bot", "R", "assigned"),
    ("38", "Bot", "D", "related"), ("13", "User", "H", "assigned"),
]
MOVE = dict(requestId="move", taskId="38", fromKind="Chat", fromId="review",
            fromRevision=1, toKind="Chat", toId="new", toRevision=0)
UNLINK = dict(requestId="drop", taskId="38", targetKind="Chat", targetId="design",
              expectedRevision=1, linked=False)


class Links(unittest.TestCase):
    def setUp(self):
        self.book = Book()
        self.original = deepcopy(self.book.outside)
        for i, (task, kind, target, mark) in enumerate(ROWS):
            self.book.write(requestId=str(i), taskId=task, targetKind=kind, targetId=target,
                            linked=True, mark=mark, expectedRevision=0)

    def tearDown(self):
        self.assertEqual(self.book.outside, self.original)  # history, draft, grants, receipts
        self.assertEqual(self.book.calls, [])  # no calls at the simulated boundary

    def rejected(self, error, data, **options):
        before = deepcopy(self.book.__dict__)
        with self.assertRaisesRegex(Failure, "^" + error + "$"):
            self.book.write(**data, **options)
        self.assertEqual(self.book.__dict__, before)

    def test_counter_control(self):
        probe = Book()
        operations = ["start", "query", "dispatch", "disclose", "approve", "delete-file"]
        for operation in operations:
            with self.assertRaisesRegex(Failure, "forbidden-effect"):
                probe.effect(operation)
        self.assertEqual(probe.calls, operations)

    def test_manifest(self):
        for name, request in [("SetTaskLink", UNLINK), ("TransferTaskLink", MOVE)]:
            spec = API[name]
            required = {k for k, t in spec["fields"].items() if not t.endswith("?")}
            self.assertEqual(required, set(request))
            self.assertEqual((spec["effect"], spec["permission"]), ("write", "write"))
        self.assertEqual(set(API["TaskLink"]["states"]), {"related", "assigned"})
        self.assertEqual(set(API["Task"]["states"]),
                         {"pending", "active", "review", "completed", "cancelled"})
        self.book.write(**UNLINK)
        for event in self.book.events:
            expected = dict(API["TaskLinkChanged"]["fields"])
            if not event["linked"]:
                del expected["mark"]
            self.assertEqual(set(event), set(expected))
            for field, value in event.items():
                self.assertIs(type(value), {"integer": int, "boolean": bool}.get(expected[field], str))

    def test_no_project_two_way(self):
        b = self.book
        self.assertEqual(b.projects, {})
        self.assertEqual(b.outside["messages"]["free"], ["一句问答"])
        self.assertEqual(b.find(target=("Chat", "free")), [])
        self.assertEqual(b.find(target=("Chat", "design"), mark="assigned"), [("38", "Chat", "design")])
        self.assertEqual(len(b.find(target=("Chat", "design"), mark="related")), 3)
        self.assertEqual(len(b.find(task="38")), 5)
        self.assertEqual(len(b.find(target=("Bot", "R"), mark="assigned")), 2)
        self.assertNotIn(("38", "Bot", "D"), b.find(task="38", mark="assigned"))

    def test_unlink_and_aba(self):
        b = self.book
        before = b.find(task="38")
        b.write(**UNLINK)
        self.assertEqual(b.find(task="38"), [k for k in before if k[-1] != "design"])
        self.assertEqual(len(b.find(target=("Chat", "design"))), 2)
        self.assertEqual(len(b.events), 11)
        self.rejected("conflict", dict(UNLINK, requestId="old", expectedRevision=0,
                                       linked=True, mark="assigned"))
        b.write(**dict(UNLINK, requestId="restore", expectedRevision=2, linked=True, mark="assigned"))
        self.rejected("conflict", dict(UNLINK, requestId="stale"))
        self.assertEqual(b.find(task="38"), before)
        self.assertEqual(b.events[-1]["revision"], 3)
        self.assertEqual(b.write(**UNLINK), [2])  # original result, never reapply old removal
        self.assertEqual(len(b.events), 12)

    def test_transfer_both_directions(self):
        b = self.book
        self.assertEqual(b.write(**MOVE), [2, 1])
        self.assertEqual(b.events[-2]["changeId"], b.events[-1]["changeId"])
        self.assertEqual(b.find(target=("Chat", "review"), mark="assigned"), [("9", "Chat", "review")])
        self.assertEqual(b.find(target=("Chat", "new")), [("38", "Chat", "new")])
        self.assertIn(("38", "Bot", "R"), b.find(task="38", mark="assigned"))
        b.write(**dict(MOVE, requestId="hand", fromKind="Bot", fromId="R", toKind="User", toId="H"))
        self.assertEqual(b.find(task="38", mark="assigned"),
                         [("38", "Chat", "design"), ("38", "Chat", "new"), ("38", "User", "H")])
        self.assertEqual(len(b.events), 14)

    def test_partial_failure_and_lost_ack(self):
        b = self.book
        self.rejected("interrupted", MOVE, interrupt=True)
        self.assertEqual(len(b.events), 10)
        b.write(**MOVE)  # response lost, reopen the committed snapshot
        self.book = deepcopy(b)
        self.assertEqual(self.book.write(**MOVE), [2, 1])
        self.assertEqual(len(self.book.events), 12)
        self.rejected("reused", dict(MOVE, toId="hub"))
        self.rejected("conflict", dict(MOVE, requestId="stale"))

    def test_stale_destination_and_noop(self):
        self.rejected("conflict", dict(MOVE, toId="hub"))
        self.rejected("invalid", dict(MOVE, toId="review", toRevision=1))
        self.rejected("invalid", dict(MOVE, toKind="User", toId="H"))
        self.assertEqual(self.book.write(**dict(UNLINK, linked=True, mark="assigned")), [1])
        self.assertEqual(len(self.book.events), 10)

    def test_revoke_and_filter(self):
        b = self.book
        b.writable.remove(("Chat", "new"))
        self.rejected("denied", MOVE)
        b.write(**UNLINK)
        b.visible.remove(("Chat", "design"))
        self.rejected("denied", UNLINK)  # replay must not disclose the old result
        self.assertFalse(any(k[-1] == "design" for k in b.find(task="9")))
        b.visible.remove(("Task", "38"))
        self.assertEqual(b.find(target=("Bot", "R")), [("9", "Bot", "R")])
        self.rejected("denied", dict(UNLINK, targetId="missing"))

    def test_downgrade_and_malformed(self):
        for change in (dict(mark="assigned"), dict(linked=True), dict(linked=True, mark="owner"),
                       dict(linked=0), dict(expectedRevision=True), dict(grant="execute")):
            self.rejected("invalid", dict(UNLINK, **change))
        self.rejected("invalid", {k: v for k, v in UNLINK.items() if k != "linked"})
        self.book.marks[("38", "Chat", "design")] = "future"
        self.rejected("unsupported", UNLINK)
        with self.assertRaisesRegex(Failure, "unsupported"):
            self.book.find(task="38")
        for state in ("expired", "revoked", "unknown", "legacy"):
            self.book.access = state
            self.rejected("denied", MOVE)
            with self.assertRaisesRegex(Failure, "denied"):
                self.book.find(task="38")


class Lifecycle(unittest.TestCase):
    def test_cycles_and_scoped_wait(self):
        deps = {}
        add_dependency(deps, "A", "B", "publish")
        add_dependency(deps, "B", "C", "write")
        for edge in [("C", "A"), ("A", "A")]:
            with self.assertRaisesRegex(Failure, "cycle"):
                add_dependency(deps, *edge, "read")
        self.assertEqual(len(deps), 2)
        self.assertTrue(allowed_scope(deps, "A", "draft", set()))
        self.assertFalse(allowed_scope(deps, "A", "publish", set()))
        self.assertTrue(allowed_scope(deps, "A", "publish", {"B"}))

    def test_pause_archive_return_and_version(self):
        t = dict(phase="pending", paused=False, archived=False, version=None)
        with self.assertRaisesRegex(Failure, "basis"):
            advance(t, "start")
        advance(t, "start", "accepted")
        advance(t, "archive")
        advance(t, "pause")
        with self.assertRaisesRegex(Failure, "paused"):
            advance(t, "submit", "C")
        advance(t, "resume")
        advance(t, "submit", "C")
        for bad in (("38", "B", "accepted"), ("9", "C", "accepted"),
                    ("38", "C", "adopted"), "run-ok", None):
            with self.assertRaisesRegex(Failure, "basis"):
                advance(t, "complete", bad)
        advance(t, "return", ("38", "C", "returned"))
        self.assertEqual(t["phase"], "review")
        with self.assertRaisesRegex(Failure, "basis"):
            advance(t, "complete", ("38", "C", "accepted"))
        advance(t, "start", "accepted")
        advance(t, "submit", "D")
        advance(t, "complete", ("38", "D", "accepted"))
        self.assertEqual(t["phase"], "completed")
        advance(t, "reopen")
        self.assertEqual(t, dict(phase="pending", paused=False, archived=True, version=None))
        advance(t, "cancel", "no longer needed")
        self.assertEqual(t["phase"], "cancelled")

    def test_cancelled_return_requires_reopen(self):
        t = dict(phase="pending", paused=False, archived=True, version=None)
        advance(t, "start", "accepted")
        advance(t, "submit", "C")
        advance(t, "return", ("38", "C", "returned"))
        advance(t, "cancel", "no longer needed")
        self.assertEqual(t["phase"], "cancelled")
        cancelled = t.copy()
        with self.assertRaisesRegex(Failure, "^invalid$"):
            advance(t, "start", "accepted")
        self.assertEqual(t, cancelled)

        advance(t, "reopen")
        self.assertEqual(t, dict(phase="pending", paused=False, archived=True, version=None))
        with self.assertRaisesRegex(Failure, "^basis$"):
            advance(t, "start")
        advance(t, "start", "accepted")
        self.assertEqual(t["phase"], "active")

    def test_project_links_and_revocation(self):
        project = {"revision": 1, "links": set()}
        catalog = {("Source", "s"): (2, "available"), ("Chat", "c"): (4, "active"),
                   ("Task", "t"): (5, "active")}
        for kind in ("Bot", "User"):
            with self.assertRaisesRegex(Failure, "invalid"):
                project_link(project, 1, kind, "member", 1, catalog, True)
        for kind, name, version in [("Source", "s", 2), ("Chat", "c", 4), ("Task", "t", 5)]:
            project_link(project, project["revision"], kind, name, version, catalog, True)
        self.assertEqual(project["revision"], 4)
        catalog["Source", "s"] = (3, "revoked")
        with self.assertRaisesRegex(Failure, "conflict"):
            project_link(project, 4, "Source", "s", 2, catalog, False)
        project_link(project, 4, "Source", "s", 3, catalog, False)
        with self.assertRaisesRegex(Failure, "unavailable"):
            project_link(project, 5, "Source", "s", 3, catalog, True)
        self.assertEqual(project, {"revision": 5, "links": {("Chat", "c"), ("Task", "t")}})

    def test_project_preview_and_shared_source(self):
        source = ("Source", "shared")
        projects = {k: {"revision": 1, "links": {source}} for k in ("p", "q")}
        preview = preview_project(projects["p"], [])
        projects["p"]["revision"] += 2  # same visible set after detach and reattach
        with self.assertRaisesRegex(Failure, "conflict"):
            remove_project(projects, "p", preview, [])
        preview = preview_project(projects["p"], [])
        with self.assertRaisesRegex(Failure, "conflict"):
            remove_project(projects, "p", preview, ["unknown-run"])
        blocked = preview_project(projects["p"], ["unknown-run"])
        with self.assertRaisesRegex(Failure, "blocked"):
            remove_project(projects, "p", blocked, ["unknown-run"])
        self.assertEqual(len(projects), 2)
        remove_project(projects, "p", preview_project(projects["p"], []), [])
        self.assertEqual(projects, {"q": {"revision": 1, "links": {source}}})


if __name__ == "__main__":
    unittest.main(verbosity=2)
