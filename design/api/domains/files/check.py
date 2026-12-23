"""P1-H 的合成演练。只读同目录的设计稿，无文件系统或 Git 执行端。"""
import json
from dataclasses import replace
from pathlib import Path
from unittest import TestCase, main

from rehearsal import Desk, Location, Tree, ReturnChannel


class Examples(TestCase):
    def setUp(self):
        self.d = Desk()
        self.scene = self.d.scene.copy()

    def tearDown(self):
        self.assertEqual(self.scene, self.d.scene, "不能搬走草稿、选区、焦点或改写原位置")

    def test_same_name_same_head(self):
        d = self.d
        self.assertEqual(d.choose("前端"), "clarify")
        self.assertEqual(d.choose("L2"), "L2")
        self.assertEqual(d.check_location(d.primary), "ready")
        for field, value in dict(host="other", root="same-label", directory="substitute",
                                 scope="root", repo="clone", tree="main", head="new",
                                 branch=None, content="dirty", generation=9).items():
            with self.subTest(field=field):
                self.assertEqual(d.check_location(replace(d.primary, **{field: value})), "stale")
        self.assertEqual(d.calls, [])

    def test_local_and_external(self):
        d = self.d
        self.assertEqual(d.pick(1, 3), "😀")
        self.assertEqual(d.pick(1, 2), "range")
        self.assertEqual(d.pick(-1, 1), "range")
        self.assertEqual(d.pick(True, 3), "range")
        self.assertEqual(d.pick(1, 1), "range")
        self.assertEqual(d.pick(1, 99), "range")
        self.assertEqual(d.calls, [])
        self.assertEqual(d.read_external(grant=False), "denied")
        self.assertEqual(d.read_external(), "C")
        self.assertEqual(d.calls, [("read", "L2", "C")])
        self.assertEqual(d.drop(0), "conflict")
        self.assertEqual(d.drop(1), "removed")
        self.assertEqual(d.preview(), "missing")

    def test_revoke_between_read_and_return(self):
        d = self.d
        d.pick(1, 3)
        self.assertEqual(d.read_external(interrupt=d.revoke), "revoked")
        self.assertEqual(d.read_external(), "revoked")
        self.assertEqual(d.preview(), "revoked")
        self.assertEqual(d.pick(1, 3), "revoked")
        self.assertEqual(d.cache, {})
        self.assertEqual(d.events, ["selected", "revoked"])
        self.assertEqual(d.calls, [("read", "L2", "C")])
        self.assertEqual(d.restore(), "unavailable")

    def test_new_version_old_evidence(self):
        d = self.d
        d.pick(1, 3)
        self.assertEqual(d.restore(), "original")
        self.assertEqual(d.observe("next", 2, "D"), "updated")
        self.assertEqual(d.observe("next", 2, "D"), "duplicate")
        self.assertEqual(d.observe("next", 2, "E"), "conflict")
        self.assertEqual(d.observe("late", 1, "B"), "historical")
        self.assertEqual(d.observe("gap", 4, "F"), "resync")
        self.assertEqual(d.preview(), "stale")
        self.assertEqual(d.restore(), "relocate")
        self.assertEqual((d.version, d.reference[0]), ("D", "C"))
        self.assertEqual(d.calls, [])

    def test_reference_change_during_read(self):
        d = self.d
        self.assertEqual(d.read_external(), "missing")
        d.pick(1, 3)
        first = ReturnChannel(d)
        self.assertEqual(d.read_external(interrupt=lambda: d.drop(1)), "stale")
        self.assertEqual(d.read_external(), "missing")
        d.pick(1, 3)
        self.assertEqual(first.deliver(), "local")
        self.assertEqual(d.read_external(interrupt=lambda: d.observe("next", 2, "D")), "stale")
        self.assertEqual(d.read_external(), "stale")
        self.assertEqual(d.calls, [("read", "L2", "C"), ("read", "L2", "C")])

    def test_plain_and_switch(self):
        d = self.d
        plain = Location(repo=None, tree=None, head=None, branch=None)
        self.assertEqual(d.check_location(plain, expected=plain, git=False), "ready")
        self.assertEqual(d.check_location(d.primary, git=False), "unsupported")
        for option in ("linked", "contained", "reachable", "writer_free", "current_grant",
                       "extra_read", "known_protocol"):
            with self.subTest(option=option):
                self.assertNotEqual(d.check_location(d.primary, **{option: False}), "ready")
        self.assertEqual(d.calls, [])

    def test_remove_requires_fresh_preview(self):
        d = self.d
        p = d.plan()
        for identity in ("main", "branch", "task"):
            tree = Tree(identity=identity)
            self.assertEqual(d.submit("q", d.plan(tree=tree), tree=tree), "blocked")
        self.assertEqual(d.submit("q", p, confirm=False), "approval")
        self.assertEqual(d.submit("q", p, now=p.expires), "expired")
        self.assertEqual(d.submit("q", p, execute=False), "denied")
        self.assertEqual(d.submit("q", p, grant_revision=2), "stale")
        self.assertEqual(d.submit("q", p, tree=Tree(identity="other")), "stale")
        self.assertEqual(d.submit("q", p, tree=Tree(revision=2)), "stale")
        self.assertEqual(d.calls, [])
        self.assertEqual(d.submit("q", p), "verified")
        self.assertEqual(d.submit("q", p), "verified")
        self.assertEqual(d.submit("q", d.plan("create")), "conflict")
        self.assertEqual(d.calls, [("remove", "W2")])
        self.assertEqual(d.kept, {"branch", "chat", "task"})

    def test_no_force_and_no_takeover(self):
        for manager in ("harness", "external", "unknown", None):
            tree = Tree(manager=manager)
            self.assertEqual(self.d.submit("q", self.d.plan(tree=tree), tree=tree), "blocked")
        for risk in ("main", "unmerged", "index", "modified", "untracked", "ignored",
                     "locked", "active", "referenced", "unknown", "writer_unresolved"):
            with self.subTest(risk=risk):
                tree = Tree(risks=(risk,))
                self.assertEqual(self.d.submit("q", self.d.plan(tree=tree), tree=tree), "blocked")
        self.assertEqual(self.d.calls, [])

    def test_create_without_harness(self):
        d = self.d
        for risk in ("occupied_path", "occupied_branch", "protected"):
            tree = Tree(risks=(risk,))
            self.assertEqual(d.submit("q", d.plan("create", tree), tree=tree), "blocked")
        self.assertEqual(d.submit("q", d.plan("create")), "verified")
        self.assertEqual(d.calls, [("create", "new-slot")])

    def test_loss_partial_and_reopen(self):
        d = self.d
        p = d.plan()
        self.assertEqual(d.submit("q", p, outcome="unknown"), "unknown")
        d = d.reopen()
        self.assertEqual(d.submit("q", p), "unknown")
        self.assertEqual(d.submit("another", p), "reconcile")
        self.assertEqual(d.reconcile("q", grant=False), "denied")
        self.assertEqual(d.reconcile("q", identity="different"), "unknown")
        self.assertEqual(d.reconcile("q", directory=False, registered=True), "partial")
        self.assertEqual(d.submit("next", p), "reconcile")
        self.assertEqual(d.calls, [("remove", "W2"), ("query", "q"), ("query", "q")])
        self.assertEqual(d.scene, self.scene)

    def test_create_unknown_and_reconcile(self):
        d = self.d
        plan = d.plan("create")
        self.assertEqual(d.submit("create-1", plan, outcome="unknown"), "unknown")
        self.assertEqual(d.submit("create-2", plan), "reconcile")
        self.assertEqual(d.reconcile("create-1", identity="new-slot"), "verified")
        self.assertEqual(d.submit("create-2", plan), "blocked")
        self.assertEqual(d.calls, [("create", "new-slot"), ("query", "create-1")])
        self.assertIn("new-slot", d.kept)

    def test_cross_harness(self):
        d = self.d
        d.pick(1, 3)
        c = ReturnChannel(d)
        self.assertEqual(c.deliver(disclose=False), "denied")
        self.assertEqual(c.deliver(waiting=False), "local")
        self.assertEqual(c.replay_rule(), "local")
        self.assertEqual(d.calls, [])
        self.assertEqual(c.deliver(lost=True), "unknown")
        self.assertEqual(c.deliver(), "unknown")
        self.assertEqual(c.replay_rule(), "reconcile")
        restored = d.reopen()
        self.assertEqual(ReturnChannel(restored).deliver(), "unknown")
        self.assertEqual(restored.calls, d.calls)
        self.assertEqual(c.runs, ["B1", "B2"])
        self.assertEqual(d.calls, [("disclose", "B1/tool", "C", "😀")])
        d.revoke()
        self.assertEqual(c.deliver(), "revoked")

    def test_no_implicit_cleanup(self):
        d = self.d
        for event in ("task.done", "chat.archived", "session.ended", "switch", "window.closed"):
            self.assertEqual(d.view(event), "original")
        self.assertEqual(d.view("unlink"), "unavailable")
        self.assertEqual(d.check_location(d.primary), "denied")
        self.assertEqual(d.read_external(), "unavailable")
        self.assertEqual(d.submit("q", d.plan()), "denied")
        self.assertEqual(d.choose("L1"), "L1")
        self.assertIn("W2", d.kept)
        self.assertEqual(d.calls, [])

    def test_no_retarget_or_resend(self):
        d = self.d
        self.assertEqual(d.submit("q", replace(d.plan(), target="main")), "stale")
        self.assertEqual(d.calls, [])
        d.pick(1, 3)
        channel = ReturnChannel(d)
        self.assertEqual(channel.deliver(), "returned")
        self.assertEqual(channel.replay_rule(), "returned")
        self.assertEqual(d.calls, [("disclose", "B1/tool", "C", "😀")])
        other = ReturnChannel(d, call="B1/next")
        d.observe("next", 2, "D")
        self.assertEqual(other.deliver(), "stale")
        self.assertEqual(len(d.calls), 1)

    def test_chat_fixtures(self):
        # #9 提供整段模拟发/查次数和终态。这里仅消费通知，观察 files 的副作用。
        rows = (Path(__file__).parent / "README.md").read_text().splitlines()
        cases = [line.split(" | ")[0][2:] for line in rows if line.startswith("| chat.")]
        self.assertEqual(cases, ["chat." + name for name in
                         "ready loading empty offline denied not-sent unknown revoked expired accepted".split()])
        traces = {
            "ready": ["send", "reply"], "loading": ["blocked"], "empty": ["blocked"],
            "offline": ["blocked"], "denied": ["blocked"], "not-sent": ["not-sent"],
            "unknown": ["send", "unknown", "query", "unknown", "query", "accepted"],
            "revoked": ["send", "revoked", "unknown"], "expired": ["send", "expired", "unknown"],
            "accepted": ["send", "accepted"],
        }
        for line in rows:
            if not line.startswith("| chat."):
                continue
            case, sends, queries, result, _ = line.strip("| ").split(" | ")
            trace = traces[case[5:]]
            with self.subTest(case=case):
                self.assertEqual((int(sends), int(queries), result),
                                 (trace.count("send"), trace.count("query"), trace[-1]))
                desk = Desk()
                desk.pick(1, 3)
                for event in trace:
                    self.assertEqual(desk.view(event), "original")
                self.assertEqual(desk.scene, self.scene)
                self.assertEqual(desk.preview(), "😀")
                self.assertEqual(desk.calls, [])

    def test_manifest(self):
        folder = Path(__file__).parent
        doc = json.loads((folder / "contract.json").read_text())
        readme = (folder / "README.md").read_text()
        for name in doc["exports"]:
            self.assertIn(name, readme)
        for effect, names in {
            "query": "InspectLocation ReadMaterial InspectGit",
            "read": "BrowseMaterials PreviewReference ReadGit PreviewGit",
            "write": "RegisterMaterial SelectReference RemoveReference RevokeSource",
            "dispatch": "SubmitGit",
            "disclose": "DiscloseReference",
        }.items():
            for name in names.split():
                self.assertEqual(doc["exports"][name]["effect"], effect)
        for key in ("sourceId", "materialId", "versionId", "start", "end"):
            self.assertIn(key, doc["exports"]["Reference"]["fields"])


if __name__ == "__main__":
    main(verbosity=2)
