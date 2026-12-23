"""Synthetic observations only. Run with unittest discover, no service or accounts."""
from dataclasses import replace
import json
from pathlib import Path
import unittest

from rehearsal import Desk, Intent, Observation, ReturnChannel, selected_route


class Boundaries(unittest.TestCase):
    def setUp(self):
        self.d = Desk()
        self.s = self.d.current
        self.i = Intent(self.s)

    def test_local_view_external_view_observe_resume_and_writer(self):
        d = self.d
        self.assertEqual(d.read("W"), ["S1"])
        self.assertEqual(d.read("other"), [])
        self.assertFalse(d.observe("inspect", permitted=False))
        self.assertFalse(d.observe("subscribe", side_effect_free=False))
        self.assertFalse(d.calls)
        self.assertTrue(d.observe("inspect"))
        self.assertTrue(d.observe("subscribe"))
        self.assertFalse(d.writers)
        self.assertEqual(d.submit(self.i, approved=False), "blocked")
        self.assertEqual(d.calls, {"inspect": 1, "subscribe": 1})
        self.assertEqual(d.submit(self.i), "accepted")
        self.assertEqual(d.submit(replace(self.i, request="second")), "busy")
        self.assertEqual(d.calls["send"], 1)
        d.select(replace(self.s, connection=2))
        self.assertFalse(d.subscribed())
        self.assertTrue(d.writers)

    def test_chat_target_resolves_only_by_route_in_same_chat(self):
        chat = {"id": "W", "targetId": "t"}
        target = {"id": "t", "chatId": "W", "routeId": "ra"}
        labels = {"A": "前端", "B": "前端"}
        routes = {"ra": {"id": "ra", "chatId": "W", "harnessId": "A"},
                  "rb": {"id": "rb", "chatId": "other", "harnessId": "B"}}
        self.assertEqual(labels["A"], labels["B"])
        self.assertEqual(selected_route(chat, target, routes)["harnessId"], "A")
        for edit in ({"routeId": "rb"}, {"routeId": "missing"}, {"chatId": "other"},
                     {"id": "old"}, {"routeId": None, "harnessId": "A"}):
            self.assertIsNone(selected_route(chat, dict(target, **edit), routes))
        self.assertFalse(self.d.calls)

    def test_same_label_or_thread_is_not_identity(self):
        for field in ("source", "account", "profile", "harness", "chat"):
            d = Desk()
            other = replace(self.s, **{field: "other"})
            d.select(other)
            d.refresh()
            self.assertEqual(d.submit(Intent(other)), "blocked", field)
            self.assertFalse(d.observe("inspect"))
            self.assertEqual(d.calls, {"refresh": 1})
        d = self.d
        d.select(replace(self.s, harness="alias"))
        d.refresh()
        # A second registration of the same native key cannot acquire another owner.
        self.assertEqual(d.submit(Intent(d.current, mode="new", session=None)), "conflict")
        self.assertEqual(d.read("W"), ["S1"])
        self.assertEqual(d.events, [])

    def test_selection_aba_and_late_catalog(self):
        d = self.d
        a1 = d.current
        d.select(replace(a1, harness="B", source="vendorB"))
        b = d.current
        d.select(a1)
        for old in (b, a1):
            self.assertFalse(d.refresh(response=old))
        self.assertIsNone(d.catalog)
        self.assertEqual(d.submit(self.i), "blocked")
        self.assertTrue(d.refresh(models=("m9",)))
        self.assertEqual(d.submit(Intent(d.current)), "blocked")
        self.assertEqual(d.calls, {"refresh": 3})
        self.assertEqual(d.draft, Desk.ORIGINAL)

    def test_scope_drift_including_same_path_replacement(self):
        for name in ("host", "directory", "checkout", "version", "connection",
                     "instance", "policy", "target", "client", "protocol", "options"):
            d = Desk()
            d.current = replace(self.s, **{name: "changed"})
            self.assertFalse(d.refresh(response=self.s), name)
            self.assertEqual(d.submit(self.i), "blocked", name)
            self.assertEqual(d.submit(Intent(d.current)), "blocked", name)
            self.assertEqual(d.calls["acquire"], 0)
        for kwargs in ({"complete": False}, {"models": ()}, {"actions": ("inspect",)}):
            d = Desk()
            d.refresh(**kwargs)
            self.assertEqual(d.submit(self.i), "blocked")
        for attr in ("bounded", "compatible", "idle"):
            d = Desk()
            setattr(d, attr, False)
            self.assertEqual(d.submit(self.i), "blocked")
            self.assertFalse(d.calls)
        d = Desk()
        d.now = d.catalog.expires
        self.assertEqual(d.submit(self.i), "blocked")
        self.assertFalse(d.calls)

    def test_subscription_requires_live_read_scope(self):
        d = self.d
        self.assertFalse(d.refresh(permitted=False))
        self.assertTrue(d.observe("subscribe"))
        self.assertTrue(d.subscribed())
        d.read_enabled = False
        self.assertFalse(d.subscribed())
        self.assertFalse(d.observe("inspect"))
        self.assertEqual(d.calls, {"subscribe": 1})
        d = Desk()
        d.observe("subscribe")
        d.now = d.read_expiry
        self.assertFalse(d.subscribed())
        self.assertFalse(d.observe("subscribe"))

    def test_revalidation_after_acquire_and_same_selection_refresh(self):
        d = self.d
        self.assertEqual(d.submit(self.i, still_valid=False), "not-sent")
        self.assertEqual(d.calls, {"acquire": 1})
        self.assertFalse(d.writers)
        d = Desk()
        original = d.current
        self.assertTrue(d.refresh(revision=2))
        self.assertFalse(d.refresh(revision=1))
        self.assertEqual(d.catalog.revision, 2)
        self.assertEqual(d.submit(Intent(original)), "blocked")
        self.assertEqual(d.submit(Intent(original, capability=2)), "accepted")

    def test_fork_only_approved_prefix_and_new_identity(self):
        d = self.d
        d.select(replace(self.s, chat="child"))
        d.refresh()
        fork = Intent(d.current, mode="fork", session=None, source="S1",
                      cutoff=1, parts=("question",))
        for bad in (replace(fork, parts=("question", "private")),
                    replace(fork, cutoff=None), replace(fork, source="missing")):
            self.assertEqual(d.submit(bad), "blocked")
        for flag in ("disclose", "source_read", "exact", "independent"):
            self.assertEqual(d.submit(fork, **{flag: False}), "blocked")
        self.assertEqual(d.calls, {"refresh": 1})
        self.assertEqual(d.submit(fork, native="a7"), "conflict")
        self.assertEqual(d.read("child"), [])
        self.assertEqual(d.submit(fork, native="different"), "conflict")
        self.assertEqual(d.calls["send"], 1)
        self.assertEqual(d.read("W"), ["S1"])
        clean = Desk()
        clean.select(d.current)
        clean.refresh()
        fork = replace(fork, scope=clean.current)
        self.assertEqual(clean.submit(fork, native="a8"), "accepted")
        self.assertEqual(clean.read("child"), ["S2"])
        self.assertEqual(clean.events, [("SessionBound", "S2", "child", "r1")])
        self.assertEqual(clean.payloads, [("question",)])
        self.assertEqual(clean.read("W"), ["S1"])
        self.assertEqual(clean.submit(fork), "accepted")
        self.assertEqual(len(clean.events), 1)

    def test_unknown_creation_reconciles_only_original(self):
        d = self.d
        create = Intent(self.s, mode="new", session=None)
        self.assertEqual(d.submit(create, native=None), "unknown")
        self.assertEqual(d.submit(replace(create, request="retry")), "busy")
        d.select(replace(self.s, chat="elsewhere", account="other"))
        self.assertEqual(d.submit(create), "unknown")
        wrong = Observation("r1", d.current, "a8")
        self.assertEqual(d.check("q1", "r1", wrong), "unknown")
        self.assertEqual(d.read("elsewhere"), [])
        right = Observation("r1", self.s, "a8")
        self.assertEqual(d.check("q2", "r1", right), "accepted")
        self.assertEqual(d.read("W"), ["S1", "S2"])
        self.assertEqual(d.current.chat, "elsewhere")
        self.assertEqual(d.calls, {"acquire": 1, "send": 1, "lookup": 2})
        self.assertEqual(len(d.events), 1)
        self.assertEqual(d.draft, Desk.ORIGINAL)

    def test_racing_claims_on_one_native_identity(self):
        for first, second in (("W", "other"), ("other", "W")):
            d = Desk()
            scopes = {"W": d.current}
            for chat in ("W", "other"):
                if chat != "W":
                    d.select(replace(d.current, chat=chat))
                    d.refresh()
                    scopes[chat] = d.current
                create = Intent(d.current, request=chat, mode="new", session=None)
                self.assertEqual(d.submit(create, grant=chat, native=None), "unknown")
            for chat, outcome in ((first, "accepted"), (second, "conflict")):
                proof = Observation(chat, scopes[chat], "shared")
                self.assertEqual(d.check("q-" + chat, chat, proof), outcome)
            self.assertEqual(d.events, [("SessionBound", "S2", first, first)])
            self.assertIn("S2", d.read(first))
            self.assertNotIn("S2", d.read(second))
            self.assertEqual(d.calls, {"acquire": 2, "send": 2, "refresh": 1, "lookup": 2})

    def test_not_sent_requires_fresh_permission_and_request(self):
        d = self.d
        self.assertEqual(d.submit(self.i, acquired=False), "not-sent")
        self.assertFalse(d.writers)
        self.assertEqual(d.submit(self.i), "not-sent")
        self.assertEqual(d.submit(replace(self.i, model="m9")), "conflict")
        again = replace(self.i, request="r2")
        self.assertEqual(d.submit(again), "spent")
        self.assertEqual(d.submit(again, grant="new"), "accepted")
        self.assertEqual(d.calls, {"acquire": 2, "send": 1})

    def test_waiting_tool_disconnect_then_rule_replay(self):
        for lost, expected in ((False, "delivered"), (True, "unknown")):
            d = Desk()
            self.assertEqual(d.submit(self.i), "accepted")  # B1
            d.select(replace(self.s, harness="B", source="vendorB"))
            d.refresh()
            review = Intent(d.current, request="rule1:rev2:trigger3:step4", mode="new", session=None,
                            parts=("C",))
            self.assertEqual(d.submit(review, native="a7", grant="review"), "accepted")
            self.assertEqual(d.read("W"), ["S1", "S2"])
            self.assertEqual(d.payloads, [(), ("C",)])
            channel = ReturnChannel(d, self.s, "tool1")
            self.assertEqual(channel.give("wrong", self.s), "report-only")
            self.assertEqual(channel.give("tool1", d.current), "report-only")
            self.assertEqual(channel.give("tool1", self.s, lost=lost), expected)
            self.assertEqual(channel.give("tool1", self.s), expected)
            self.assertEqual(d.submit(review, grant="review"), "accepted")
            self.assertEqual(d.submit(review, grant="replay"), "conflict")
            # Same rule revision, trigger and step. Its frozen input cannot change.
            self.assertEqual(d.submit(replace(review, parts=("D",)), grant="review"), "conflict")
            self.assertEqual(d.calls, {"acquire": 2, "send": 2, "refresh": 1, "return": 1})
            self.assertEqual(len(d.attempts), 2)
            self.assertEqual(d.default, "S1")
            self.assertEqual(d.draft, Desk.ORIGINAL)
        for flag in ("waiting", "disclose", "supported"):
            channel = ReturnChannel(d, self.s, "tool2")
            self.assertEqual(channel.give("tool2", self.s, **{flag: False}), "report-only")
        self.assertEqual(d.calls["return"], 1)

    def test_manifest_has_no_execution_shortcut(self):
        spec = json.loads(Path(__file__).with_name("contract.json").read_text())
        actions = {k: (v["effect"], v["permission"]) for k, v in spec["exports"].items()
                   if v["kind"] == "action"}
        self.assertEqual(actions, {
            "ReadHarness": ("read", "read"), "PreviewSessionRoute": ("read", "read"),
            "InspectNativeSession": ("query", "external_read"),
            "SubscribeNativeSession": ("query", "external_read"),
            "RefreshHarnessCapabilities": ("query", "external_read")})
        self.assertEqual(spec["exports"]["Session"]["fields"]["chatId"], "id")


# #9 collab/chat.js, via #38 SCENARIOS.md. Whole sequence, not per click.
EXPECTED = {
    "ready": ("reply", 1, 0), "loading": ("blocked", 0, 0),
    "empty": ("blocked", 0, 0), "offline": ("blocked", 0, 0),
    "denied": ("blocked", 0, 0), "not-sent": ("not-sent", 0, 0),
    "unknown": ("accepted", 1, 2), "revoked": ("unknown", 1, 0),
    "expired": ("unknown", 1, 0), "accepted": ("accepted", 1, 0),
}


class OrdinaryChat(unittest.TestCase):
    def test_ten_scenarios(self):
        for case, expected in EXPECTED.items():
            with self.subTest(scenario="chat." + case):
                d = Desk()
                intent = Intent(d.current)
                if case == "loading":
                    d.catalog = None
                if case == "empty":
                    d.refresh(models=())
                if case == "offline":
                    d.online = False
                lost = case in ("unknown", "revoked", "expired")
                result = d.submit(intent, approved=case != "denied", acquired=case != "not-sent",
                                  native=None if lost else "a7", finished=case == "ready")
                self.assertEqual(d.submit(intent, approved=case != "denied"), result)
                if lost:
                    d.draft = ("new", 2, 1, "composer")
                    d.select(replace(d.current, harness="B"))
                    d.can_check = case != "revoked"
                    d.now = d.read_expiry if case == "expired" else 1
                    wrong = Observation("r1", intent.scope, "wrong")
                    right = Observation("r1", intent.scope, "a7")
                    self.assertEqual(d.check("q1", "r1", wrong), "unknown")
                    self.assertEqual(d.check("q1", "r1", right), "unknown")
                    result = d.check("q2", "r1", right)
                    self.assertEqual(d.draft, ("new", 2, 1, "composer"))
                else:
                    self.assertEqual(d.draft, Desk.ORIGINAL)
                self.assertEqual((result, d.calls["send"], d.calls["lookup"]), expected)
                self.assertEqual(d.calls["acquire"], int(expected[1] or case == "not-sent"))
                self.assertEqual(bool(d.writers), result in ("accepted", "unknown"))
