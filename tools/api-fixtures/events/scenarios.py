"""Stable fault-injection scenarios for the #65 simulator.

Each scenario is deterministic for a fixed seed. Synthetic rows derive from
the mainline candidate samples in design/api/domains/ (events, delivery,
execution, project): the C-version manual trial, the late B automated test,
the un-adjudicated review run and the task-link transfer pair. No real
accounts, models, adapters or files are touched.
"""
from dataclasses import replace

from model import (DEFAULT_SEED, SOURCES, Core, Failure, Link, Reader, Row,
                   normalize_event, replay_expected, verify_reader)


class Sim:
    def __init__(self, seed=DEFAULT_SEED, bugs=()):
        self.core = Core(bugs)
        self.reader = Reader(self.core)
        self.seed = seed
        self.assertions = []

    def check(self, name, ok):
        self.assertions.append({"name": name, "ok": bool(ok)})

    def expect_reject(self, name, op, reason):
        try:
            op()
        except Failure as err:
            self.check(name, str(err) == reason)
        else:
            self.check(name, False)


def scenario_out_of_order_batches(sim):
    """Later batch first, replay, crash before apply, late duplicate."""
    c, r = sim.core, sim.reader
    c.grant("view", 1000)
    r.open()
    c.now = 1
    c.publish("u1", Row(("Run", "review"), "复检未核清", "C", 1, 1))
    one = r.pull()
    c.now = 2
    c.publish("u2", Row(("Run", "review"), "已受理，暂无结果", "C", 2, 2))
    two = c.read(r.q, r.sub, one.end)
    sim.expect_reject("later-batch-first-rejected-gap", lambda: r.apply(two), "gap")
    sim.check("rows-untouched-after-gap", r.rows == {})
    sim.check("re-read-from-own-cursor", r.pull() == one)
    sim.expect_reject("crash-before-apply-raised", lambda: r.apply(one, crash=True), "crash")
    sim.check("crash-preserves-rows-and-cursor", r.rows == {} and r.cursor == one.start)
    r.sync()
    r.sync()
    r.apply(one)  # late duplicate of an applied batch
    sim.check("cursor-never-regresses", r.cursor == two.end)
    row = r.rows.get(("Run", "review"))
    sim.check("final-row-is-accepted",
              bool(row) and row.summary == "已受理，暂无结果" and row.revision == 2)


def scenario_duplicate_replay_idempotent(sim):
    """Duplicate events and batches are idempotent; conflicts quarantine."""
    c, r = sim.core, sim.reader
    c.grant("view", 1000)
    r.open()
    row = Row(("Delivery", "auto"), "B 自动测试通过", "B", 1, 1)
    c.publish("e1", row)
    c.publish("e1", row)  # same event, same content: ignored
    c.publish("e1", replace(row, summary="同号异内容"))  # conflict: quarantined
    batch = r.pull()
    r.apply(batch)
    before = (dict(r.rows), r.cursor)
    r.apply(batch)  # duplicate batch replay
    sim.check("duplicate-batch-ignored", (dict(r.rows), r.cursor) == before)
    sim.check("single-row-per-key", list(r.rows) == [("Delivery", "auto")])
    sim.check("conflict-quarantined",
              len(c.quarantine) == 1
              and c.quarantine[0]["reason"] == "same-event-different-content")
    sim.check("row-not-overwritten", r.rows[("Delivery", "auto")].summary == "B 自动测试通过")
    sim.check("full-replay-identical",
              {k: v for k, v in r.rows.items()} == replay_expected(c, len(c.log), r.q))


def scenario_revocation_zero_reads(sim):
    """Revoked read grant: zero queries, zero reads; re-grant needs new query."""
    c, r = sim.core, sim.reader
    c.grant("view", 1000)
    c.publish("u", Row(("Run", "review"), "复检未核清", "C", 1, 1))
    c.publish("d1", Row(("Decision", "trial"), "本人已试用 C，自动测试未知", "C", 1, 2))
    c.publish("d2", Row(("Delivery", "auto"), "B 自动测试通过", "B", 1, 3))
    r.open()
    c.now = 1
    c.publish("v", Row(("Run", "review"), "已受理，暂无结果", "C", 2, 4))
    pending = r.pull()
    # True multi-paging: the first page is not the last, so its cursor is a
    # real page cursor; revocation strikes between page one and page two.
    first_page = c.page(r.q, limit=1)
    sim.check("snapshot-has-following-pages", first_page.kind == "page")
    old_sub, old_page = r.sub, first_page.cursor
    queries_before = c.counts.get("external_queries", 0)
    c.revoke("view")
    sim.expect_reject("pending-batch-after-revoke-denied", lambda: r.apply(pending), "denied")
    sim.check("reader-cleared-after-revoke", r.rows == {} and r.cursor is None)
    sim.expect_reject("page-after-revoke-denied", lambda: c.page(r.q), "denied")
    sim.expect_reject("mid-paging-second-page-denied",
                      lambda: c.page(r.q, old_page, limit=1), "denied")
    sim.expect_reject("reconcile-after-revoke-denied", lambda: c.reconcile_run("run-1"), "denied")
    sim.check("zero-external-queries",
              c.counts.get("external_queries", 0) == queries_before)
    # Reading history or holding a subscription is not a write grant.
    sim.expect_reject(
        "view-history-is-not-write-grant",
        lambda: c.link_evidence("req-ev", "ev", "report", "del", 1, "doc", "C",
                                "auto-test", "auto", "pass"),
        "denied")
    sim.check("zero-evidence-writes", c.counts.get("evidence_writes", 0) == 0)
    c.grant("view", 1000)
    sim.check("revoke-drops-old-subscription", old_sub not in c.subs)
    sim.expect_reject("old-cursor-rejected-after-regrant",
                      lambda: c.subscribe(r.q, pending.start, "again"), "reset")
    sim.expect_reject("old-subscription-handle-unrecoverable",
                      lambda: c.resume(r.q, old_sub, pending.start), "closed")
    r.open("again")
    sim.check("regrant-requires-new-snapshot-and-subscription",
              r.sub in c.subs and c.subs[r.sub][0] == r.q)
    row = r.rows.get(("Run", "review"))
    sim.check("regrant-shows-latest-only",
              bool(row) and row.summary == "已受理，暂无结果" and row.revision == 2)


def scenario_disconnect_reconnect_resume(sim):
    """Paused subscription resumes from the last applied cursor."""
    c, r = sim.core, sim.reader
    c.grant("view", 1000)
    r.open()
    c.now = 1
    c.publish("d1", Row(("Decision", "trial"), "本人已试用 C，自动测试未知", "C", 1, 1))
    first = r.pull()  # fetched, then the connection drops before apply
    c.pause(r.sub)
    sim.expect_reject("read-while-paused-fails", r.pull, "paused")
    c.now = 2
    c.publish("d2", Row(("Run", "review"), "复检未核清", "C", 1, 2))
    old_sub = r.sub
    r.resume()
    sim.check("resume-keeps-subscription", r.sub == old_sub)
    sim.check("replay-returns-same-batch", r.pull() == first)
    r.apply(r.pull())
    second = r.pull()
    sim.check("catch-up-single-change", len(second.changes) == 1)
    r.apply(second)
    r.apply(first)  # replayed old batch must be ignored
    sim.check("final-rows-after-resume",
              set(r.rows) == {("Decision", "trial"), ("Run", "review")})
    sim.check("no-duplicate-applies", len(r.applied) == 2)


def scenario_epoch_change_stale_handles(sim):
    """Generation changes invalidate old cursors, batches, receipts, events."""
    c, r = sim.core, sim.reader
    c.grant("view", 1000)
    c.publish("u", Row(("Run", "review"), "复检未核清", "C", 1, 1))
    r.open()
    pending = r.pull()
    old_sub = r.sub
    c.rotate_epoch("connection")  # connection generation change
    sim.expect_reject("old-generation-batch-rejected", lambda: r.apply(pending), "denied")
    sim.check("reader-cleared-after-rotation", r.rows == {} and r.cursor is None)
    sim.expect_reject("old-generation-grant-denied", lambda: c.page(r.q), "denied")
    c.grant("view", 1000)  # re-authorize under the new generation
    sim.expect_reject("old-subscription-stays-closed",
                      lambda: c.resume(r.q, old_sub, pending.start), "closed")
    r.open("new")
    row = r.rows.get(("Run", "review"))
    sim.check("new-generation-view-consistent",
              bool(row) and row.summary == "复检未核清" and row.revision == 1)
    # receipts and events stamped with an old generation never pollute the new
    c.grant("execute", 1000)
    run = c.submit_run("req-t1", "doc", "v1")
    c.record_receipt("rc-old", run.id, "harness", "ext-old", "accepted",
                     run.revision, 6, epoch=run_epoch_before(c))
    sim.check("old-epoch-receipt-ignored",
              "record_receipt:old-epoch" in c.rejections
              and c.runs[run.id].state == "unknown")
    c.publish("stale-gen", Row(("Delivery", "auto"), "B 自动测试通过", "B", 1, 1),
              epoch=run_epoch_before(c))
    sim.check("old-epoch-event-ignored",
              "publish:old-epoch" in c.rejections
              and ("Delivery", "auto") not in c.current)
    c.record_receipt("rc-new", run.id, "harness", "ext-new", "accepted",
                     run.revision, 7)
    sim.check("new-epoch-receipt-applies", c.runs[run.id].state == "accepted")
    c.rotate_epoch("service")  # service / protocol generation change
    sim.expect_reject("second-rotation-denied-again", lambda: c.page(r.q), "denied")
    sim.expect_reject("second-rotation-sync-denied", r.sync, "denied")
    sim.check("two-rotations-recorded",
              [e["kind"] for e in c.epoch_changes] == ["connection", "service"])


def run_epoch_before(core):
    return core.epoch - 1


def scenario_link_pair_snapshot_required(sim):
    """Task-link transfer needs a complete pair snapshot; no partial writes."""
    c, r = sim.core, sim.reader
    c.grant("view", 1000)
    left = Link("T", "Chat", "a", "assigned", 1)
    right = Link("T", "Chat", "b", "related", 1)
    c.seed_link(left)
    c.seed_link(right)
    r.open()
    move = dict(taskId="T", targetKind="Chat", revision=2, changeId="transfer")
    notice_a = dict(move, targetId="a", eventId="a2")  # legacy: no linked/mark
    notice_b = dict(move, targetId="b", eventId="b2", linked=True)
    new_left = replace(left, mark="related", revision=2)
    new_right = replace(right, mark="assigned", revision=2)
    full = {left.pair: new_left, right.pair: new_right}
    sim.expect_reject("missing-end-rejects-whole-batch",
                      lambda: c.link_commit([notice_b, notice_a],
                                            {right.pair: new_right}),
                      "reset")
    sim.check("no-partial-write-on-missing-end",
              c.links[left.pair] == left and c.links[right.pair] == right
              and r.pull().changes == ())
    c.link_commit([notice_a, notice_b], full)  # both ends re-read together
    batch = r.pull()
    sim.check("both-ends-in-one-batch", len(batch.changes) == 2)
    sim.expect_reject("crash-before-apply-raised", lambda: r.apply(batch, crash=True), "crash")
    left_key = ("TaskLink", "T", "Chat", "a")
    right_key = ("TaskLink", "T", "Chat", "b")
    sim.check("crash-keeps-old-relations",
              r.rows[left_key].summary == "assigned" and r.rows[right_key].summary == "related")
    r.sync()
    kept = r.rows.get(left_key)
    sim.check("missing-fields-never-unbind",
              kept is not None and kept.summary == "related" and not kept.deleted)
    moved = r.rows.get(right_key)
    sim.check("both-ends-updated-together",
              kept is not None and kept.summary == "related"
              and moved is not None and moved.summary == "assigned")
    # Either notice alone triggers an authorized re-read of its own pair and
    # is applied immediately; it never waits for or guesses the other end.
    solo_left = replace(new_left, mark="assigned", revision=4)
    back_a = dict(move, targetId="a", eventId="a4", revision=4,
                  changeId="transfer-back", linked=True, mark="assigned")
    c.link_notice(back_a, {left.pair: solo_left})
    r.sync()
    sim.check("single-notice-rereads-own-pair",
              r.rows[left_key].summary == "assigned"
              and r.rows[right_key].summary == "assigned")
    # A stale or wrong pair snapshot resets without touching current rows.
    stale_b = dict(move, targetId="b", eventId="b4", revision=5,
                   changeId="transfer-back")
    sim.expect_reject("stale-pair-snapshot-resets",
                      lambda: c.link_notice(stale_b, {right.pair: new_right}), "reset")
    sim.expect_reject("wrong-pair-snapshot-resets",
                      lambda: c.link_notice(stale_b, {left.pair: solo_left}), "reset")
    sim.check("resets-keep-current-rows",
              r.rows[left_key].summary == "assigned"
              and r.rows[right_key].summary == "assigned")
    c.link_notice(notice_a, full)  # re-delivered event: dedup, not merged by changeId
    sim.check("shared-changeid-never-merges", r.pull().changes == ())
    removed = replace(solo_left, revision=5, deleted=True)
    removal = dict(notice_a, revision=5, eventId="a3", changeId="unlink", linked=False)
    c.link_notice(removal, {left.pair: removed})
    r.sync()
    sim.check("explicit-removal-with-snapshot",
              left_key not in r.rows and right_key in r.rows)


def scenario_same_version_different_target(sim):
    """Same version string on another target/criterion/method never validates."""
    c = sim.core
    c.grant("view", 1000)
    c.grant("evidence", 1000)
    point_b = c.register_delivery("del-B", "1.0", "doc-B", "auto-test", "auto")
    point_c = c.register_delivery("del-C", "1.0", "doc-C", "auto-test", "auto")
    c.link_evidence("req-evB", "ev-B", "report-1", "del-B", 1, "doc-B", "1.0",
                    "auto-test", "auto", "pass")
    sim.expect_reject("cross-target-evidence-rejected",
                      lambda: c.record_decision("req-x1", point_c, 1, "accept", ["ev-B"]),
                      "no-support")
    c.link_evidence("req-evC2", "ev-C2", "report-2", "del-C", 1, "doc-C", "1.0",
                    "manual-trial", "manual", "pass")
    sim.expect_reject("cross-criterion-evidence-rejected",
                      lambda: c.record_decision("req-x2", point_c, 1, "accept", ["ev-C2"]),
                      "no-support")
    c.link_evidence("req-evM", "ev-M", "report-5", "del-C", 2, "doc-C", "1.0",
                    "auto-test", "manual", "pass")
    sim.expect_reject("method-mismatch-rejected",
                      lambda: c.record_decision(
                          "req-x3", point_c, c.points[point_c].revision,
                          "accept", ["ev-M"]),
                      "no-support")
    sim.expect_reject("old-version-evidence-rejected",
                      lambda: c.link_evidence("req-evOld", "ev-old", "report-3", "del-C",
                                              3, "doc-C", "0.9", "auto-test", "auto", "pass"),
                      "wrong-evidence")
    c.link_evidence("req-evC", "ev-C", "report-4", "del-C", 3, "doc-C", "1.0",
                    "auto-test", "auto", "pass")
    c.record_decision("req-ok", point_c, c.points[point_c].revision, "accept", ["ev-C"])
    sim.check("matching-evidence-accepts", c.points[point_c].state == "accepted")
    sim.check("other-target-point-untouched", c.points[point_b].state == "pending")


def scenario_late_evidence_and_receipt(sim):
    """Late B evidence fills only B; late receipts bind the original attempt."""
    c = sim.core
    c.grant("view", 1000)
    c.grant("evidence", 1000)
    c.grant("execute", 1000)
    c.grant("query", 1000)
    point_c = c.register_delivery("del-C", "C", "doc-C", "manual-trial", "manual")
    c.link_evidence("req-evC", "ev-C", "report-c", "del-C", 1, "doc-C", "C",
                    "manual-trial", "manual", "pass")
    c.record_decision("req-accC", point_c, 1, "accept", ["ev-C"])
    c_revision = c.points[point_c].revision
    point_b = c.register_delivery("del-B", "B", "doc-B", "auto-test", "auto")
    c.link_evidence("req-evB", "ev-B", "report-b", "del-B", 1, "doc-B", "B",
                    "auto-test", "auto", "pass")
    sim.check("late-b-never-touches-c",
              c.points[point_c].revision == c_revision
              and c.points[point_c].state == "accepted")
    c.record_decision("req-accB", point_b, 1, "accept", ["ev-B"])
    sim.check("b-accepted-on-own-history", c.points[point_b].state == "accepted")
    run_t1 = c.submit_run("req-t1", "doc", "v1")
    c.grant("execute", 1000)  # separate fresh approval for the retry
    run_t2 = c.submit_run("req-t2", "doc", "v2")
    c.record_receipt("rc-2", run_t2.id, "harness", "ext-2", "accepted",
                     run_t2.revision, 5)
    sim.check("newer-attempt-accepted", c.runs[run_t2.id].state == "accepted")
    c.record_receipt("rc-1", run_t1.id, "harness", "ext-1", "accepted",
                     run_t1.revision, 6)
    sim.check("late-receipt-binds-original-attempt",
              c.runs[run_t1.id].state == "accepted" and c.runs[run_t1.id].revision == 2)
    sim.check("late-receipt-never-overwrites-newer",
              c.runs[run_t2.id].revision == 2)
    c.record_receipt("rc-3", run_t2.id, "harness", "ext-3", "succeeded",
                     run_t2.revision - 1, 7)
    sim.check("stale-revision-receipt-rejected",
              "record_receipt:stale-revision" in c.rejections
              and c.runs[run_t2.id].state == "accepted")
    # A not_sent proof against an accepted run is a contradiction: it is
    # quarantined for adjudication and never overwrites state or revision.
    t2_before = c.runs[run_t2.id]
    c.record_receipt("rc-4", run_t2.id, "harness", "ext-4", "not_sent",
                     t2_before.revision, 8)
    sim.check("contradictory-receipt-quarantined",
              "record_receipt:contradiction" in c.rejections
              and any(item["reason"] == "contradictory-receipt"
                      for item in c.quarantine))
    sim.check("contradiction-never-overwrites",
              c.runs[run_t2.id] == t2_before)
    c.grant("execute", 1000)
    run_t3 = c.submit_run("req-t3", "doc", "v3")
    dispatches = c.counts["dispatches"]
    observed = c.reconcile_run(run_t3.id)
    sim.check("reconcile-returns-unknown", observed.state == "unknown")
    sim.check("unknown-never-auto-resends", c.counts["dispatches"] == dispatches)


def scenario_revision_mismatch_rejected(sim):
    """Old revisions are rejected; tombstones block resurrection."""
    c, r = sim.core, sim.reader
    c.grant("view", 1000)
    c.grant("evidence", 1000)
    c.grant("execute", 1000)
    r.open()
    run = c.submit_run("req-t1", "doc", "v1")
    c.record_receipt("rc-1", run.id, "harness", "e1", "accepted", 1, 1)
    c.record_receipt("rc-2", run.id, "harness", "e2", "succeeded", 2, 2)
    c.record_receipt("rc-3", run.id, "harness", "e3", "accepted", 1, 3)
    sim.check("terminal-run-ignores-late-receipt",
              "record_receipt:terminal" in c.rejections)
    sim.check("terminal-state-sticks", c.runs[run.id].state == "succeeded")
    point = c.register_delivery("del", "C", "doc", "auto-test", "auto")
    c.link_evidence("req-ev", "ev", "rep", "del", 1, "doc", "C",
                    "auto-test", "auto", "pass")
    sim.expect_reject("old-point-revision-rejected",
                      lambda: c.record_decision("req-x", point, 9, "accept", ["ev"]),
                      "revision-conflict")
    row_v1 = Row(("Delivery", "auto"), "B 自动测试通过", "B", 1, 1)
    c.publish("e-d1", row_v1)
    r.sync_all()
    sim.check("row-visible-before-removal", ("Delivery", "auto") in r.rows)
    c.publish("e-d2", replace(row_v1, revision=3, updated=3, deleted=True))
    r.sync_all()
    sim.check("row-removed", ("Delivery", "auto") not in r.rows)
    c.publish("e-d3", row_v1)  # old revision replay
    r.sync_all()
    sim.check("old-revision-never-resurrects", ("Delivery", "auto") not in r.rows)


def scenario_decision_guards(sim):
    """Decision guards: no empty basis, terminal points closed, returns need reason."""
    c = sim.core
    c.grant("view", 1000)
    c.grant("evidence", 1000)
    point = c.register_delivery("del", "C", "doc", "auto-test", "auto")
    c.link_evidence("req-ev", "ev", "rep", "del", 1, "doc", "C",
                    "auto-test", "auto", "pass")
    c.link_evidence("req-ev2", "ev-other", "rep2", "del", 2, "doc", "C",
                    "other-criterion", "auto", "pass")
    revision = c.points[point].revision
    # An empty basis can never accept a criterion.
    sim.expect_reject("empty-evidence-rejected",
                      lambda: c.record_decision("req-e0", point, revision, "accept", []),
                      "no-support")
    # A basis of only other-criterion evidence is rejected, as is a positive
    # plus unrelated mix: the whole set must support the criterion.
    sim.expect_reject("mixed-basis-rejected",
                      lambda: c.record_decision("req-e1", point, revision,
                                                "accept", ["ev", "ev-other"]),
                      "no-support")
    sim.check("rejections-change-nothing",
              c.points[point].revision == revision and c.points[point].state == "pending")
    # A return requires a concrete reason.
    for blank in ("", "   "):
        sim.expect_reject(f"blank-return-reason-rejected-{len(blank)}",
                          lambda b=blank: c.record_decision(
                              "req-r" + str(len(b)), point, revision, "return", [],
                              reason=b),
                          "invalid")
    sim.check("blank-reason-keeps-state",
              c.points[point].revision == revision and c.points[point].state == "pending")
    # Accept once, then the terminal point has no normal decision actions.
    c.record_decision("req-ok", point, revision, "accept", ["ev"])
    accepted_revision = c.points[point].revision
    sim.expect_reject("accepted-reject-second-accept",
                      lambda: c.record_decision("req-a2", point, accepted_revision,
                                                "accept", ["ev"]),
                      "closed")
    sim.expect_reject("accepted-reject-return",
                      lambda: c.record_decision("req-a3", point, accepted_revision,
                                                "return", [], reason="理由"),
                      "closed")
    # Idempotent replay of the same request returns the original outcome.
    again = c.record_decision("req-ok", point, accepted_revision, "accept", ["ev"])
    sim.check("idempotent-replay-no-side-effects",
              again.state == "accepted" and again.revision == accepted_revision
              and len(c.decisions) == 1)
    # A correction must name the current decision and change conclusion or basis.
    sim.expect_reject("correction-without-reference-rejected",
                      lambda: c.record_decision("req-c0", point, accepted_revision,
                                                "return", [], reason="理由",
                                                supersedes_ids=["dec-99"]),
                      "correction-required")
    sim.expect_reject("no-change-correction-rejected",
                      lambda: c.record_decision("req-c1", point, accepted_revision,
                                                "accept", ["ev"],
                                                supersedes_ids=["dec-1"]),
                      "invalid")
    c.record_decision("req-c2", point, accepted_revision, "return", [],
                      reason="依据不足", supersedes_ids=["dec-1"])
    sim.check("correction-applies",
              c.points[point].state == "returned"
              and c.decisions[-1]["supersedesId"] == "dec-1")
    returned_revision = c.points[point].revision
    sim.expect_reject("returned-reject-second-return",
                      lambda: c.record_decision("req-r2", point, returned_revision,
                                                "return", [], reason="再次退回"),
                      "closed")
    sim.expect_reject("returned-reject-accept",
                      lambda: c.record_decision("req-r3", point, returned_revision,
                                                "accept", ["ev"]),
                      "closed")
    # 已退回不能再次退回, even through the correction path with a fresh
    # basis and reason (delivery README:83).
    history = list(c.decisions)
    sim.expect_reject("returned-correction-return-rejected",
                      lambda: c.record_decision("req-c3", point, returned_revision,
                                                "return", ["ev"], reason="新理由",
                                                supersedes_ids=["dec-2"]),
                      "closed")
    sim.check("rejected-re-return-keeps-history",
              c.points[point].revision == returned_revision
              and c.decisions == history)
    # Every correction needs a concrete reason, accept included.
    for blank in ("", "   "):
        sim.expect_reject(f"correction-accept-blank-reason-{len(blank)}",
                          lambda b=blank: c.record_decision(
                              "req-c4" + str(len(b)), point, returned_revision,
                              "accept", ["ev"], reason=b,
                              supersedes_ids=["dec-2"]),
                          "invalid")
    sim.check("blank-correction-reason-keeps-state",
              c.points[point].revision == returned_revision
              and c.points[point].state == "returned")
    # The allowed direction still works: returned corrected to accepted with
    # supporting evidence, a reason and a changed conclusion.
    c.record_decision("req-c5", point, returned_revision, "accept", ["ev"],
                      reason="补充依据后验收", supersedes_ids=["dec-2"])
    sim.check("returned-correction-accept-applies",
              c.points[point].state == "accepted"
              and c.decisions[-1]["supersedesId"] == "dec-2")
    # Deferred points allow resume and return, never a plain accept.
    point_d = c.register_delivery("del-D", "C", "doc-D", "auto-test", "auto")
    c.link_evidence("req-evd", "ev-D", "repD", "del-D", 1, "doc-D", "C",
                    "auto-test", "auto", "pass")
    c.record_decision("req-d1", point_d, 1, "defer", [])
    sim.expect_reject("deferred-reject-plain-accept",
                      lambda: c.record_decision("req-d2", point_d, 2, "accept", ["ev-D"]),
                      "invalid")
    sim.expect_reject("deferred-return-needs-reason",
                      lambda: c.record_decision("req-d3", point_d, 2, "return", []),
                      "invalid")
    c.record_decision("req-d4", point_d, 2, "resume", [])
    sim.check("resume-restores-pending",
              c.points[point_d].state == "pending"
              and c.points[point_d].decision_id is None)
    c.record_decision("req-d5", point_d, 3, "accept", ["ev-D"])
    sim.check("resumed-point-accepts", c.points[point_d].state == "accepted")


def scenario_dedup_key_and_monotonicity(sim):
    """Composite dedup key (archive, source, account, eventId); state is monotonic."""
    c, r = sim.core, sim.reader
    c.grant("view", 1000)
    r.open()
    row = Row(("Delivery", "auto"), "B 自动测试通过", "B", 1, 1)
    c.publish("evt-7", row, source="delivery", account="alpha")
    c.publish("evt-7", row, source="delivery", account="alpha")  # identical replay
    c.publish("evt-7", replace(row, summary="同号异内容"),
              source="delivery", account="alpha")  # conflict: quarantined
    other = Row(("Delivery", "beta"), "B 自动测试通过", "B", 1, 2)
    c.publish("evt-7", other, source="delivery", account="beta")  # another account
    sim.check("same-key-conflict-quarantined",
              len(c.quarantine) == 1
              and c.quarantine[0]["reason"] == "same-event-different-content")
    sim.check("quarantine-records-composite-key",
              c.quarantine[0]["origin"] == ["archive-local", "delivery", "alpha", "evt-7"])
    sim.check("other-account-not-contaminated",
              c.current[("Delivery", "beta")].summary == "B 自动测试通过"
              and ("Delivery", "auto") in c.current)
    # State monotonicity is verified separately from dedup: an older unknown
    # event must never roll back a newer accepted row.
    c.publish("acc", Row(("Run", "review"), "已受理，暂无结果", "C", 2, 2),
              source="execution", account="alpha")
    c.publish("late", Row(("Run", "review"), "复检未核清", "C", 1, 3),
              source="execution", account="alpha")
    sim.check("older-unknown-never-regresses",
              c.current[("Run", "review")].revision == 2
              and c.current[("Run", "review")].summary == "已受理，暂无结果")
    r.sync_all()
    sim.check("reader-sees-both-accounts",
              ("Delivery", "auto") in r.rows and ("Delivery", "beta") in r.rows)
    sim.check("reader-row-stays-accepted",
              r.rows[("Run", "review")].revision == 2)


def scenario_envelope_source_normalization(sim):
    """Source envelope identity/timestamp variants normalize explicitly."""
    c = sim.core
    c.grant("view", 1000)
    # events ViewChanged uses `id`; other domains use `eventId`.
    by_id = normalize_event("ViewChanged", "acct", {"id": "vc-9", "rowId": "r",
                                                    "revision": 1})
    by_event = normalize_event("TaskLinkChanged", "acct",
                               {"eventId": "vc-9", "revision": 1, "at": 12})
    sim.check("identity-field-variants-normalized",
              by_id.event_id == by_event.event_id == "vc-9"
              and by_id.source == "events" and by_event.source == "project")
    # occurredAt / at / recordedAt map to one field; chat events have none.
    sim.check("timestamp-variants-mapped",
              by_event.occurred == 12 and by_id.occurred is None
              and normalize_event("ChatChanged", "acct",
                                  {"eventId": "c1", "revision": 1}).occurred is None
              and normalize_event("DeliveryChanged", "acct",
                                  {"eventId": "d1", "revision": 1,
                                   "recordedAt": 9}).occurred == 9)
    sim.expect_reject("missing-identity-field-rejected",
                      lambda: normalize_event("ViewChanged", "acct", {"rowId": "r"}),
                      "envelope-missing-id")
    # An unknown event kind is rejected explicitly, never a raw KeyError.
    sim.expect_reject("unknown-event-kind-rejected",
                      lambda: normalize_event("UnknownEvent", "acct",
                                              {"eventId": "u1"}),
                      "unsupported")
    # A foreign archive is refused at the entry point instead of being
    # silently folded into the local dedup namespace.
    foreign = normalize_event("TaskLinkChanged", "acct",
                              {"eventId": "vc-9", "revision": 1, "at": 13},
                              archive="archive-other")
    quarantine_before = len(c.quarantine)
    probe = Row(("Run", "review"), "已受理，暂无结果", "C", 2, 1)
    sim.expect_reject("foreign-archive-rejected",
                      lambda: c.publish_envelope(foreign, probe),
                      "foreign-archive")
    sim.check("foreign-archive-quarantine-free",
              len(c.quarantine) == quarantine_before)
    # Normalized envelopes feed the composite dedup key.
    row = Row(("Run", "review"), "已受理，暂无结果", "C", 2, 1)
    c.publish_envelope(by_id, row)
    c.publish_envelope(by_id, row)  # identical replay through normalization
    c.publish_envelope(by_id, replace(row, summary="同号异内容"))
    sim.check("normalized-dedup-composite-key",
              len(c.quarantine) == 1
              and c.quarantine[0]["origin"] == ["archive-local", "events", "acct", "vc-9"]
              and c.current[("Run", "review")].summary == "已受理，暂无结果")


SCENARIOS = {
    "out-of-order-batches": scenario_out_of_order_batches,
    "duplicate-replay-idempotent": scenario_duplicate_replay_idempotent,
    "dedup-key-and-monotonicity": scenario_dedup_key_and_monotonicity,
    "revocation-zero-reads": scenario_revocation_zero_reads,
    "disconnect-reconnect-resume": scenario_disconnect_reconnect_resume,
    "epoch-change-stale-handles": scenario_epoch_change_stale_handles,
    "envelope-source-normalization": scenario_envelope_source_normalization,
    "link-pair-snapshot-required": scenario_link_pair_snapshot_required,
    "same-version-different-target": scenario_same_version_different_target,
    "late-evidence-and-receipt": scenario_late_evidence_and_receipt,
    "revision-mismatch-rejected": scenario_revision_mismatch_rejected,
    "decision-guards": scenario_decision_guards,
}


def _label(key):
    return ":".join(str(part) for part in key)


def final_state(sim):
    c, r = sim.core, sim.reader
    return {
        "epoch": c.epoch,
        "epochChanges": list(c.epoch_changes),
        "cursor": r.cursor,
        "position": r.position,
        "rows": {_label(key): {"summary": row.summary, "version": row.version,
                               "revision": row.revision, "updated": row.updated}
                 for key, row in r.rows.items()},
        "runs": {run_id: {"state": run.state, "revision": run.revision,
                          "targetVersion": run.target_version}
                 for run_id, run in c.runs.items()},
        "links": {":".join(pair): {"mark": link.mark, "revision": link.revision,
                                   "deleted": link.deleted}
                  for pair, link in c.links.items()},
        "points": {point_id: {"state": point.state, "revision": point.revision,
                              "decisionId": point.decision_id}
                   for point_id, point in c.points.items()},
        "deliveries": {delivery_id: {"version": delivery.version,
                                     "revision": delivery.revision}
                       for delivery_id, delivery in c.deliveries.items()},
        "decisions": [{"id": item["id"], "pointId": item["pointId"],
                       "action": item["action"],
                       "evidenceIds": item["evidenceIds"],
                       "supersedesId": item["supersedesId"]}
                      for item in c.decisions],
    }


COUNT_SEMANTICS = {
    "attemptCounts": ("pages, reads, subscribes and resumes count local "
                      "entry attempts, including ones rejected by "
                      "authorization before any external effect"),
    "externalEffects": ("external_queries, dispatches, evidence_writes and "
                        "decision_writes count real external side effects "
                        "only; a revoked grant keeps them at zero"),
}


def run_scenario(name, seed=DEFAULT_SEED, bugs=()):
    sim = Sim(seed, bugs)
    try:
        SCENARIOS[name](sim)
    except Failure as err:
        # A raised Failure escaping the scenario body is a harness error,
        # not a passing rejection: report it as a failed assertion.
        sim.check(f"scenario-completed:{err}", False)
    for problem in verify_reader(sim.core, sim.reader):
        sim.check(f"consistency:{problem}", False)
    return {
        "schema": "work.api-fixtures.events/1",
        "scenario": name,
        "seed": seed,
        "sources": SOURCES,
        "sideEffects": dict(sim.core.counts),
        "countSemantics": COUNT_SEMANTICS,
        "rejections": list(sim.core.rejections),
        "quarantine": list(sim.core.quarantine),
        "finalState": final_state(sim),
        "assertions": sim.assertions,
        "result": "pass" if all(item["ok"] for item in sim.assertions) else "fail",
    }
