"""Assertions for the #64 offline simulator. Stdlib unittest, no I/O."""
from dataclasses import replace
from itertools import permutations
import unittest

import scenarios
from simulator import Archive, Composer, FAULTS, Proof, Scene, Trace, World

CANONICAL = {
    "chat.ready": ("reply", 1, 0, "reply"),
    "chat.loading": ("loading", 0, 0, "blocked"),
    "chat.empty": ("empty", 0, 0, "blocked"),
    "chat.offline": ("offline", 0, 0, "blocked"),
    "chat.denied": ("denied", 0, 0, "blocked"),
    "chat.not-sent": ("not-sent", 0, 0, "not-sent"),
    "chat.unknown": ("lost", 1, 2, "accepted"),
    "chat.revoked": ("revoked", 1, 0, "unknown"),
    "chat.expired": ("expired", 1, 0, "unknown"),
    "chat.accepted": ("accepted", 1, 0, "accepted"),
}


class ScenarioTable(unittest.TestCase):
    def test_canonical_ten_match_design(self):
        fixtures = scenarios.load_fixtures()
        rows = {row["name"]: row for row in fixtures["scenarios"]}
        self.assertEqual(set(CANONICAL) & set(rows), set(CANONICAL))
        for name, (fixture, sends, reads, result) in CANONICAL.items():
            with self.subTest(name=name):
                row = rows[name]
                self.assertEqual((row["fixture"], row["sends"], row["reads"], row["result"]),
                                 (fixture, sends, reads, result))

    def test_all_scenarios_pass(self):
        report = scenarios.run_report(scenarios.load_fixtures())
        self.assertTrue(report["summary"]["ok"])
        self.assertEqual(report["summary"]["scenarios"], 13)
        self.assertEqual(report["summary"]["passed"], 13)
        for record in report["scenarios"]:
            with self.subTest(name=record["name"]):
                self.assertTrue(record["ok"],
                                [a for a in record["assertions"] if not a["ok"]])

    def test_faults_are_detected(self):
        report = scenarios.run_report(scenarios.load_fixtures())
        self.assertEqual(report["summary"]["faults"], len(FAULTS))
        for entry in report["faults"]:
            with self.subTest(fault=entry["name"]):
                self.assertTrue(entry["detected"])
                self.assertTrue(entry["failedAssertions"])

    def test_fault_targets(self):
        report = scenarios.run_report(scenarios.load_fixtures())
        failed = {entry["name"]: set(entry["failedAssertions"]) for entry in report["faults"]}
        self.assertIn("counters", failed["auto-resend"])
        self.assertIn("counters", failed["revoked-query"])
        self.assertIn("draft-preserved", failed["receipt-clears-draft"])
        self.assertIn("stale-catalog-rejected", failed["stale-catalog"])
        self.assertIn("counters", failed["foreign-receipt"])
        self.assertIn("first-lookup-stays-unknown", failed["foreign-receipt"])

    def test_determinism(self):
        fixtures = scenarios.load_fixtures()
        first = scenarios.serialize(scenarios.run_report(fixtures))
        second = scenarios.serialize(scenarios.run_report(fixtures))
        self.assertEqual(first, second)
        self.assertTrue(first.endswith("\n"))

    def test_single_scenario_cli_shape(self):
        report = scenarios.run_report(scenarios.load_fixtures(), only="chat.unknown",
                                      with_faults=False)
        self.assertEqual(report["summary"]["scenarios"], 1)
        self.assertEqual(report["scenarios"][0]["effects"],
                         {"acquire": 1, "start": 1, "send": 1, "query": 2})


class AbaAllOrders(unittest.TestCase):
    def test_late_data_all_24_orders(self):
        for order in permutations(("old-A", "old-B", "fresh-A", "receipt")):
            with self.subTest(order=order):
                world = World()
                ui = world.editor("W")
                trace = Trace()
                ui.receive(ui.choice, ("m7",), now=world.now)
                a1 = ui.choice
                world.submit(trace, ui)
                original = trace.original
                trace.lookup("Q1", Proof(replace(original, version="C"), 1, "ack"),
                             scope_live=world.read_scope_live())
                b = ui.switch("B", "m2")
                ui.scene = Scene("写到这里，继续", 7, 2, 63)
                a3 = ui.switch("A", "m7")
                self.assertFalse(ui.ready(world.now))
                for event in order:
                    if event == "receipt":
                        trace.lookup("Q2", Proof(original, 2, "ack"),
                                     scope_live=world.read_scope_live())
                    elif event == "fresh-A":
                        self.assertTrue(ui.receive(a3, ("m7",), now=world.now))
                    else:
                        stale = a1 if event == "old-A" else b
                        models = ("m9",) if event == "old-A" else ("m2",)
                        self.assertFalse(ui.receive(stale, models, now=world.now))
                    self.assertEqual(ui.choice, a3)
                    self.assertEqual(ui.scene, Scene("写到这里，继续", 7, 2, 63))
                self.assertTrue(ui.ready(world.now))
                self.assertEqual(trace.state, "accepted")
                self.assertEqual([action for action, _ in trace.calls],
                                 ["acquire", "start", "send", "query", "query"])
                self.assertTrue(all(binding == original for _, binding in trace.calls))
                self.assertEqual(original.target, a1)
                self.assertTrue(world.owns("S1", ui))

    def test_scope_drift_loses_session(self):
        world = World()
        ui = world.editor("W")
        self.assertTrue(world.owns("S1", ui))
        ui.switch("A", "m7", account="acct2")
        self.assertFalse(world.owns("S1", ui))
        ui.switch("A", "m7", account="acct1", source="vendorB")
        self.assertFalse(world.owns("S1", ui))


class ArchiveRules(unittest.TestCase):
    def test_stale_window_and_return(self):
        store = Archive()
        first = Scene()
        second = Scene("新稿还有两行", 6, 1, 70)
        draft = store.allocate("W")
        self.assertEqual(store.allocate("W"), draft)
        self.assertIsNone(store.history.get("W"))
        self.assertEqual(store.save("k0", "W", "D9", 0, first), "invalid")
        self.assertEqual(store.save("k", "W", draft, 0, first), 1)
        self.assertEqual(store.save("k", "W", draft, 0, first), 1)
        self.assertEqual(store.save("k", "W", draft, 0, second), "conflict")
        self.assertEqual(store.save("k", "W", draft, 0, first, allowed=False), "denied")
        self.assertEqual(store.save("k2", "W", draft, 1, second), 2)
        self.assertEqual(store.save("old", "W", draft, 1, first), "stale")
        self.assertEqual(store.restore("W", 1, ("paper", "C")), ("preview", first))
        self.assertEqual(store.restore("X", 2, ("paper", "C")), ("missing", None))
        self.assertEqual(store.restore("W", 2, ("paper", "C"), dirty=True),
                         ("preview", second))
        for source in (None, ("other", "C"), ("paper", "D")):
            self.assertEqual(store.restore("W", 2, source),
                             ("relocate", replace(second, position=None)))
        self.assertEqual(store.restore("W", 2, ("paper", "C")), ("restore", second))
        moved = replace(second, version="D", position="p9")
        self.assertEqual(store.save("confirm", "W", draft, 2, moved), 3)
        self.assertEqual(store.history["W"], [first, second, moved])

    def test_selection_units(self):
        scene = Scene("甲🪴乙", 4, 1)
        self.assertTrue(scene.valid())
        for offset in (-1, 2, 5, True):
            self.assertFalse(replace(scene, focus=offset).valid())
        self.assertTrue(replace(scene, anchor=1).valid())
        # "a🪴b" is 3 code points but 4 UTF-16 code units: offset 2 splits the
        # surrogate pair even though code-point counting would accept it.
        self.assertEqual(len("a🪴b"), 3)
        self.assertEqual(len("a🪴b".encode("utf-16-le")) // 2, 4)
        self.assertFalse(Scene("a🪴b", 2, 0).valid())
        self.assertTrue(Scene("a🪴b", 3, 1).valid())


class CatalogAdmittance(unittest.TestCase):
    def test_rejected_response_has_no_side_effects(self):
        ui = Composer()
        self.assertTrue(ui.receive(ui.choice, ("m7",), now=1, expiry=5))
        self.assertFalse(ui.receive(ui.choice, ("m9",), now=4, expiry=3))
        self.assertTrue(ui.ready(4))
        self.assertFalse(ui.receive(ui.choice, ("m9",), now=1, complete=False))
        self.assertTrue(ui.ready(4))
        stale = replace(ui.choice, generation=4)
        self.assertFalse(ui.receive(stale, ("m9",), now=1, expiry=9))
        self.assertTrue(ui.ready(4))

    def test_same_choice_revision_orders_not_ttl(self):
        # revision (HarnessCapabilities.revision) decides freshness; expiry is
        # only the per-response TTL and never orders revisions.
        ui = Composer()
        self.assertTrue(ui.receive(ui.choice, ("m7",), now=1, expiry=10, revision=1))
        self.assertTrue(ui.receive(ui.choice, ("m9",), now=2, expiry=6, revision=2))
        self.assertEqual(ui.catalog[1], ("m9",))
        self.assertTrue(ui.catalog[2] == 6 and 2 < ui.catalog[2])
        self.assertFalse(ui.receive(ui.choice, ("m7",), now=2, expiry=12, revision=1))
        self.assertEqual(ui.catalog[1], ("m9",))
        self.assertFalse(ui.receive(ui.choice, ("m9",), now=2, expiry=12, revision=2))
        self.assertEqual(ui.catalog[1], ("m9",))
        self.assertTrue(ui.receive(ui.choice, ("m7", "m9"), now=3, expiry=8, revision=3))
        self.assertEqual(ui.catalog[1], ("m7", "m9"))
        self.assertFalse(ui.receive(ui.choice, ("m9",), now=9, expiry=7, revision=4))

    def test_scroll_rejects_bool(self):
        self.assertFalse(replace(Scene(), scroll=True).valid())
        self.assertFalse(replace(Scene(), scroll=False).valid())
        self.assertTrue(replace(Scene(), scroll=0).valid())
        self.assertTrue(replace(Scene(), scroll=1.5).valid())


class RequestLedger(unittest.TestCase):
    def test_same_request_id_is_idempotent_across_traces(self):
        world = World()
        ui = world.editor("W")
        ui.receive(ui.choice, ("m7",), now=world.now)
        first = Trace()
        self.assertEqual(world.submit(first, ui), "unknown")
        second = Trace()
        self.assertEqual(world.submit(second, ui), "unknown")
        self.assertEqual((second.count("acquire"), second.count("send")), (0, 0))
        self.assertEqual((first.count("acquire"), first.count("send")), (1, 1))
        self.assertEqual(world.grants["G2"]["state"], "fresh")
        ui.scene = Scene("改了内容")
        third = Trace()
        self.assertEqual(world.submit(third, ui), "conflict")
        self.assertEqual(third.calls, [])

    def test_single_writer_busy_then_release(self):
        world = World()
        ui = world.editor("W")
        ui.receive(ui.choice, ("m7",), now=world.now)
        first = Trace()
        world.submit(first, ui)
        blocked = Trace()
        self.assertEqual(world.submit(blocked, ui, key="K2", grant="G2"), "busy")
        self.assertEqual(blocked.calls, [])
        self.assertEqual(world.grants["G2"]["state"], "fresh")
        self.assertEqual(world.submit(first, ui), "unknown")
        self.assertTrue(first.receipt(first.original, 2, "succeeded"))
        self.assertFalse(first.writer)
        follow = Trace()
        self.assertEqual(world.submit(follow, ui, key="K2", grant="G2"), "unknown")
        self.assertEqual((follow.count("acquire"), follow.count("send")), (1, 1))

    def test_occupancy_isolated_by_thread_and_chat(self):
        world = World()
        ui = world.editor("W")
        ui.receive(ui.choice, ("m7",), now=world.now)
        world.submit(Trace(), ui)
        other = world.editor("X")
        other.receive(other.choice, ("m7",), now=world.now)
        peer = Trace()
        self.assertEqual(world.submit(peer, other, key="KX", grant="G2", thread="x1"),
                         "unknown")
        self.assertEqual(peer.count("send"), 1)

    def test_accepted_then_terminal_releases_writer(self):
        for terminal in ("succeeded", "failed", "interrupted"):
            with self.subTest(terminal=terminal):
                world = World()
                ui = world.editor("W")
                ui.receive(ui.choice, ("m7",), now=world.now)
                first = Trace()
                world.submit(first, ui)
                self.assertTrue(first.receipt(first.original, 2, "ack"))
                self.assertTrue(first.writer)
                self.assertEqual(world.submit(Trace(), ui, key="K2", grant="G2"), "busy")
                self.assertFalse(first.receipt(first.original, 3, "not_sent"))
                self.assertTrue(first.writer)
                wrong = replace(first.original, run="T2")
                self.assertFalse(first.receipt(wrong, 3, terminal))
                self.assertTrue(first.writer)
                self.assertTrue(first.receipt(first.original, 3, terminal))
                self.assertEqual((first.state, first.writer), (terminal, False))
                follow = Trace()
                self.assertEqual(world.submit(follow, ui, key="K2", grant="G2"), "unknown")
                self.assertEqual(follow.count("send"), 1)

    def test_accepted_lookup_with_terminal_releases(self):
        world = World()
        ui = world.editor("W")
        ui.receive(ui.choice, ("m7",), now=world.now)
        trace = Trace()
        world.submit(trace, ui)
        trace.receipt(trace.original, 2, "ack")
        trace.lookup("Q1", Proof(trace.original, 3, "ack"),
                     scope_live=world.read_scope_live())
        self.assertEqual((trace.state, trace.count("query")), ("accepted", 0))
        trace.lookup("Q2", Proof(trace.original, 3, "succeeded"),
                     scope_live=world.read_scope_live())
        self.assertEqual((trace.state, trace.writer, trace.count("query")),
                         ("succeeded", False, 1))
        follow = Trace()
        self.assertEqual(world.submit(follow, ui, key="K2", grant="G2"), "unknown")

    def test_accepted_lookup_mismatch_and_revoked(self):
        world = World()
        ui = world.editor("W")
        ui.receive(ui.choice, ("m7",), now=world.now)
        trace = Trace()
        world.submit(trace, ui)
        trace.receipt(trace.original, 2, "ack")
        wrong = Proof(replace(trace.original, thread="b9"), 3, "succeeded")
        trace.lookup("Q1", wrong, scope_live=world.read_scope_live())
        self.assertEqual((trace.state, trace.writer), ("accepted", True))
        world.read_enabled = False
        trace.lookup("Q2", Proof(trace.original, 3, "succeeded"),
                     scope_live=world.read_scope_live())
        self.assertEqual((trace.state, trace.writer, trace.count("query")),
                         ("accepted", True, 1))

    def test_now_zero_boundary(self):
        world = World()
        world.now = 0
        ui = world.editor("W")
        ui.receive(ui.choice, ("m7",), now=0, expiry=1)
        trace = Trace()
        self.assertEqual(world.submit(trace, ui), "unknown")
        self.assertEqual((trace.count("acquire"), trace.count("send")), (1, 1))
        self.assertEqual(world.grants["G1"]["state"], "spent")


class ReceiptOwnership(unittest.TestCase):
    def test_duplicate_and_foreign_receipt(self):
        world = World()
        ui = world.editor("W")
        ui.receive(ui.choice, ("m7",), now=world.now)
        trace = Trace()
        self.assertEqual(world.submit(trace, ui), "unknown")
        self.assertEqual(world.submit(trace, ui), "unknown")
        original = trace.original
        ui.scene = Scene("改了后半句")
        self.assertEqual(world.submit(trace, ui), "conflict")
        for wrong in (replace(original, target=replace(original.target, chat="X")),
                      replace(original, target=replace(original.target, harness="B")),
                      replace(original, run="T2"),
                      replace(original, thread="b9"),
                      replace(original, message="M2"),
                      replace(original, version="C"),
                      replace(original, message_revision=2),
                      replace(original, request="other"),
                      replace(original, refs=("D:1",))):
            self.assertFalse(trace.receipt(wrong, 1, "ack"))
        self.assertFalse(trace.receipt(original, 1, ""))
        self.assertTrue(trace.receipt(original, 3, "ack"))
        self.assertFalse(trace.receipt(original, 3, "ack"))
        self.assertEqual((trace.state, trace.revision, trace.count("send")),
                         ("accepted", 3, 1))

    def test_late_receipt_keeps_editor(self):
        world = World()
        ui = world.editor("W")
        ui.receive(ui.choice, ("m7",), now=world.now)
        trace = Trace()
        world.submit(trace, ui)
        ui.switch("B", "m2")
        ui.scene = Scene("新的半句话")
        before = (ui.choice, ui.scene)
        self.assertTrue(trace.receipt(trace.original, 2, "ack"))
        self.assertEqual(trace.original.target.harness, "A")
        self.assertEqual((ui.choice, ui.scene), before)
        self.assertFalse(ui.ready(world.now))

    def test_grant_not_inherited(self):
        world = World()
        ui = world.editor("W")
        ui.receive(ui.choice, ("m7",), now=world.now)
        ui.switch("B", "m2")
        ui.receive(ui.choice, ("m2",), now=world.now)
        self.assertEqual(world.submit(Trace(), ui), "denied")
        ui.switch("A", "m9")
        ui.receive(ui.choice, ("m9",), now=world.now)
        self.assertEqual(world.submit(Trace(), ui), "denied")
        ui.switch("A", "m7")
        ui.receive(ui.choice, ("m7",), now=world.now)
        self.assertEqual(world.submit(Trace(), ui), "unknown")
        world.reopen()
        self.assertFalse(ui.ready(world.now))
        ui.receive(ui.choice, ("m7",), now=world.now)
        self.assertTrue(ui.ready(world.now))
        self.assertEqual(world.submit(Trace(), ui, key="K2"), "denied")

    def test_not_sent_needs_fresh_grant(self):
        world = World()
        ui = world.editor("W")
        ui.receive(ui.choice, ("m7",), now=world.now)
        trace = Trace()
        self.assertEqual(world.submit(trace, ui, acquired=False), "not-sent")
        self.assertEqual(world.submit(trace, ui), "not-sent")
        self.assertEqual(world.submit(Trace(), ui, key="K2"), "spent")
        fresh = Trace()
        self.assertEqual(world.submit(fresh, ui, key="K2", grant="G2"), "unknown")
        self.assertEqual((fresh.count("acquire"), fresh.count("send")), (1, 1))

    def test_revoked_and_expired_zero_query(self):
        for kill in ("revoke", "expire"):
            with self.subTest(kill=kill):
                world = World()
                ui = world.editor("W")
                ui.receive(ui.choice, ("m7",), now=world.now)
                trace = Trace()
                world.submit(trace, ui)
                if kill == "revoke":
                    world.read_enabled = False
                else:
                    world.now = world.read_expiry
                trace.lookup("Q1", Proof(trace.original, 2, "ack"),
                             scope_live=world.read_scope_live())
                self.assertEqual((trace.state, trace.count("query")), ("unknown", 0))
                self.assertTrue(trace.writer)


if __name__ == "__main__":
    unittest.main(verbosity=2)
