"""Module 14. Synthetic owner outputs only. Run with python3 -I -B check.py."""
import hashlib
import json
import os
import subprocess
import sys
import unittest
from collections import Counter
from dataclasses import dataclass, replace
from pathlib import Path


class Failure(Exception):
    pass


@dataclass(frozen=True)
class Query:
    entry: str = "Task"
    term: str = ""
    user: str = "reader"
    profile: str = "local"
    scope: str = "design"
    purpose: str = "review"


@dataclass(frozen=True)
class Row:
    key: tuple
    summary: str
    version: str
    updated: int = 1
    rev: int = 1
    audience: tuple = ("Chat", "Task", "Director")
    deleted: bool = False
    summary_visible: bool = True

    def visible(self, q):
        return not self.deleted and q.entry in self.audience and q.term in self.public().summary

    def public(self):
        # Only show the independently readable identity if the summary is private.
        return replace(self, audience=(), summary=self.summary if self.summary_visible else "",
                       summary_visible=True)


DECISION = Row(("Decision", "trial"), "本人已试用 C，自动测试未知", "C")
UNKNOWN = Row(("Run", "review"), "复检未核清", "C")
ACCEPTED = replace(UNKNOWN, summary="已受理，暂无结果", rev=2)
LATE = Row(("Delivery", "auto"), "B 自动测试通过", "B", updated=2)


@dataclass(frozen=True)
class Batch:
    sub: str
    start: str
    end: str
    changes: tuple
    more: bool


@dataclass(frozen=True)
class Page:
    rows: tuple
    cursor: str
    kind: str


class Feed:
    """One trusted in-memory writer fixture, times are synthetic ticks."""
    def __init__(self):
        self.current, self.seen, self.log = {}, {}, []
        self.transaction_end, self.projected = {}, {}
        self.tokens, self.until, self.subs, self.requests, self.sent = {}, {}, {}, {}, {}
        self.now, self.floor, self.epoch, self.grant_until = 0, 0, 1, 20
        self.permitted = self.supported = True
        self.counts = Counter()

    @property
    def calls(self):
        return [key for key in self.counts if key not in {"page", "subscribe", "read", "cancel"}]

    def publish(self, event, row):
        # Fixture for already adjudicated owner observations. No caller can publish.
        origin = (row.key[0], event)  # one synthetic account per source kind
        old = self.current.get(row.key)
        if origin in self.seen:
            if self.seen[origin] != row:
                raise Failure("conflict")
            return
        if old and old.rev == row.rev and old != row:
            raise Failure("conflict")
        self.seen[origin] = row
        if not old or row.rev > old.rev:
            self.current[row.key] = row
            visible = self.projected.get(row.key)
            if (visible and not visible.summary_visible and not row.summary_visible
                    and replace(visible, rev=row.rev, updated=row.updated, summary=row.summary) == row):
                return  # a private edit cannot move a visible row or reveal a new timestamp
            self.projected[row.key] = row
            self.log.append((origin, visible, row))

    def link_notice(self, notice, snapshot):
        # Read the exact pair in the owner's authorized snapshot. No event patching.
        pair = (notice["taskId"], notice["targetKind"], notice["targetId"])
        fact = snapshot.get(pair)
        if not fact or fact.key != pair or fact.rev < notice["revision"]:
            raise Failure("reset")
        self.publish(notice["eventId"], fact)

    def link_commit(self, notices, snapshot):
        # The owner explicitly supplies transaction membership, never inferred
        # from changeId. Publish no partial result if a pair cannot be read.
        cut = len(self.log)
        state = self.current.copy(), self.seen.copy(), self.projected.copy()
        try:
            for notice in notices:
                self.link_notice(notice, snapshot)
        except Failure:
            self.current, self.seen, self.projected = state
            del self.log[cut:]
            raise
        for offset in range(cut + 1, len(self.log) + 1):
            self.transaction_end[offset] = len(self.log)

    def invalidate(self):
        self.epoch += 1
        self.permitted = False
        self.tokens.clear()
        self.subs.clear()
        self.sent.clear()
        self.requests.clear()

    def check(self, q):
        if (not self.permitted or self.now >= self.grant_until
                or (q.user, q.profile, q.scope, q.purpose) != ("reader", "local", "design", "review")
                or q.entry not in ("Chat", "Task", "Director")):
            raise Failure("denied")
        if not self.supported:
            raise Failure("unsupported")

    def token(self, q, kind, offset, rest=(), limit=None):
        # Stand-in handles only, not a token generation scheme.
        key = f"t{len(self.until)}"
        self.tokens[key] = (q, self.epoch, kind, offset, rest, limit)
        self.until[key] = min(self.now + 10, self.grant_until)
        return key

    def resolve(self, q, key, kind):
        self.check(q)
        t = self.tokens.get(key)
        if (not t or t[:3] != (q, self.epoch, kind) or self.now >= self.until[key]
                or t[3] < self.floor):
            raise Failure("reset")
        return t[3:]

    def page(self, q, cursor=None, limit=2):
        self.counts["page"] += 1
        self.check(q)
        if type(limit) is not int or not 1 <= limit <= 100:
            raise Failure("invalid")
        if cursor is None:
            cut = len(self.log)
            rows = tuple(sorted((v.public() for v in self.projected.values() if v.visible(q)),
                                key=lambda v: (-v.updated, v.key)))
        else:
            cut, rows, size = self.resolve(q, cursor, "page")
            if size != limit:
                raise Failure("reset")
        if len(rows) > limit:
            return Page(rows[:limit], self.token(q, "page", cut, rows[limit:], limit), "page")
        return Page(rows, self.token(q, "change", cut), "change")

    def subscribe(self, q, cursor, request):
        self.counts["subscribe"] += 1
        self.resolve(q, cursor, "change")
        key = (q.user, request)
        if key in self.requests:
            spec, sub = self.requests[key]
            if spec != (q, cursor):
                raise Failure("conflict")
            self.live(q, sub)
            return sub
        sub = f"s{self.epoch}-{len(self.requests)}"
        self.requests[key] = ((q, cursor), sub)
        self.subs[sub] = (q, {cursor})
        return sub

    def live(self, q, sub):
        self.check(q)
        if sub not in self.subs or self.subs[sub][0] != q:
            raise Failure("closed")

    def cancel(self, q, sub):
        self.counts["cancel"] += 1
        if sub in self.subs and self.subs[sub][0] == q:
            del self.subs[sub]
            self.sent = {k: v for k, v in self.sent.items() if k[0] != sub}

    def read(self, q, sub, cursor):
        self.counts["read"] += 1
        self.live(q, sub)
        cut, _, _ = self.resolve(q, cursor, "change")
        if cursor not in self.subs[sub][1]:
            raise Failure("reset")
        if (sub, cursor) in self.sent:
            batch = self.sent[sub, cursor]
            self.resolve(q, batch.end, "change")
            return batch
        changes, end_offset, more = [], None, False
        for offset, (origin, old, new) in enumerate(self.log[cut:], cut + 1):
            if new.visible(q):
                value = new.public()
            elif old and old.visible(q):
                value = None
            else:
                continue
            if end_offset is None:
                end_offset = self.transaction_end.get(offset, offset)
            elif offset > end_offset:
                more = True
                break
            changes.append((origin, new.key, new.rev, value))
        if not changes:
            return Batch(sub, cursor, cursor, (), False)
        # One visible commit per batch in this exercise. Never expose log positions.
        end = self.token(q, "change", end_offset)
        self.subs[sub][1].add(end)
        batch = Batch(sub, cursor, end, tuple(changes), more)
        self.sent[sub, cursor] = batch
        return batch


class Reader:
    def __init__(self, core, scene, q=Query()):
        self.c, self.scene, self.q = core, scene, q
        self.clear()

    def clear(self):
        if getattr(self, "sub", None):
            self.c.cancel(self.q, self.sub)
        self.rows, self.applied, self.revisions = {}, {}, {}
        self.cursor = self.sub = None

    def open(self, request="open"):
        self.clear()
        page = self.c.page(self.q)
        rows = list(page.rows)
        while page.kind == "page":
            page = self.c.page(self.q, page.cursor)
            rows.extend(page.rows)
        self.attach(rows, page.cursor, request)

    def attach(self, rows, cursor, request="open"):
        self.sub = self.c.subscribe(self.q, cursor, request)
        self.rows = {row.key: row for row in rows}
        self.revisions = {row.key: row.rev for row in rows}
        self.cursor = cursor

    def pull(self):
        return self.c.read(self.q, self.sub, self.cursor)

    def apply(self, batch, crash=False):
        if batch.sub != self.sub:
            return  # a delayed batch from a replaced subscription
        try:
            self.c.live(self.q, self.sub)
            self.c.resolve(self.q, self.cursor, "change")
            fingerprint = hashlib.sha256(repr(batch).encode()).digest()
            if batch.start in self.applied:
                if self.applied[batch.start] != fingerprint:
                    raise Failure("conflict")
                return
            if batch.start != self.cursor:
                raise Failure("gap")
            if not batch.changes:
                if batch.end != batch.start or batch.more:
                    raise Failure("reset")
                return
            self.c.resolve(self.q, batch.end, "change")
            rows, revisions = self.rows.copy(), self.revisions.copy()
            for _, key, rev, value in batch.changes:
                if rev <= revisions.get(key, 0):
                    raise Failure("conflict")
                if value is None:
                    rows.pop(key, None)
                elif (key, rev) == (value.key, value.rev):
                    rows[key] = value
                else:
                    raise Failure("conflict")
                revisions[key] = rev
            if crash:
                raise Failure("crash")
            self.rows, self.revisions, self.cursor = rows, revisions, batch.end
            self.applied[batch.start] = fingerprint
        except Failure as err:
            if str(err) not in ("gap", "crash"):
                self.clear()
            raise

    def sync(self):
        try:
            batch = self.pull()
        except Failure:
            self.clear()
            raise
        self.apply(batch)


class Cases(unittest.TestCase):
    def setUp(self):
        self.core = Feed()
        self.scene = ("论文", "写到一半", 7, 2, "backward")
        self.reader = Reader(self.core, self.scene)

    def tearDown(self):
        self.assertEqual(self.reader.scene, ("论文", "写到一半", 7, 2, "backward"))
        self.assertEqual(self.core.calls, [])  # no external or business command

    def test_three_entries_same_facts(self):
        c = self.core
        for row in (DECISION, UNKNOWN, LATE):
            c.publish(row.key, row)
        views = []
        for entry in ("Chat", "Task", "Director"):
            r = Reader(c, self.scene, Query(entry=entry))
            r.open(entry)
            views.append(r.rows)
        self.assertEqual(views, [{v.key: v.public() for v in (DECISION, UNKNOWN, LATE)}] * 3)
        self.assertEqual(c.counts, {"page": 6, "subscribe": 3})
        self.assertEqual(views[0][DECISION.key].summary, "本人已试用 C，自动测试未知")
        self.assertEqual(views[0][LATE.key].version, "B")

    def test_paging_ties_and_gap_before_subscribe(self):
        c, r = self.core, self.reader
        c.publish("d", DECISION)
        c.publish("u", UNKNOWN)
        c.publish("hidden", replace(LATE, key=("Delivery", "hidden"), audience=(), updated=9))
        first_page = c.page(r.q, limit=1)
        first, page = first_page.rows, first_page.cursor
        self.assertEqual(first, (DECISION.public(),))
        c.publish("late", LATE)
        last_page = c.page(r.q, page, limit=1)
        last, cursor = last_page.rows, last_page.cursor
        self.assertEqual(last, (UNKNOWN.public(),))
        with self.assertRaisesRegex(Failure, "reset"):
            c.subscribe(r.q, page, "bad")
        r.attach(first + last, cursor)
        r.sync()
        self.assertEqual(r.rows, {x.key: x.public() for x in (DECISION, UNKNOWN, LATE)})
        self.assertEqual(c.counts, {"page": 2, "subscribe": 2, "read": 1})

    def test_redact_before_matching_and_hide_private_only_edits(self):
        c, r = self.core, self.reader
        private = replace(LATE, summary_visible=False)
        c.publish("private", private)
        self.assertEqual(c.page(Query(term="自动测试")).rows, ())
        r.open()
        self.assertEqual(r.rows[private.key].summary, "")
        self.assertNotIn("自动测试", repr(r.rows))
        for q in (Query(user="visitor"), Query(scope="other"), Query(profile="other"),
                  Query(purpose="other"), Query(entry="unsupported")):
            with self.assertRaisesRegex(Failure, "denied"):
                c.page(q)
        c.publish("private-only", replace(private, rev=2, updated=10, summary="另一条私有结论"))
        self.assertEqual(r.pull().changes, ())
        self.assertEqual(c.page(r.q).rows, (private.public(),))
        c.publish("public", replace(LATE, rev=3))
        r.sync()
        self.assertEqual(r.rows[LATE.key], replace(LATE.public(), rev=3))

    def test_filtered_before_search_and_delta(self):
        c, r = self.core, self.reader
        c.publish("hidden", replace(LATE, audience=("Chat",)))
        q = Query(entry="Director", term="自动测试")
        self.assertEqual(c.page(q).rows, ())
        r.open()
        before = r.cursor
        c.publish("secret", replace(LATE, rev=2, audience=("Chat",)))
        batch = r.pull()
        self.assertEqual((batch.changes, batch.end, batch.more), ((), before, False))
        self.assertEqual(c.page(Query(entry="Chat", term="自动测试")).rows[0].rev, 2)
        c.publish("appear", replace(LATE, rev=3))
        r.sync()
        self.assertEqual(r.rows[LATE.key].rev, 3)
        c.publish("leave", replace(LATE, rev=4, audience=("Chat",)))
        r.sync()
        self.assertEqual(r.rows, {})
        self.assertTrue(all(isinstance(v, bytes) and len(v) == 32 for v in r.applied.values()))
        self.assertNotIn("自动测试", repr(r.applied))

    def test_lost_reply_replay_out_of_order_and_crash(self):
        c, r = self.core, self.reader
        r.open()
        c.publish("u", UNKNOWN)
        one = r.pull()
        c.publish("v", ACCEPTED)
        two = c.read(r.q, r.sub, one.end)
        with self.assertRaisesRegex(Failure, "gap"):
            r.apply(two)
        self.assertEqual(r.rows, {})
        self.assertTrue(two.changes)
        self.assertEqual(r.pull(), one)
        with self.assertRaisesRegex(Failure, "crash"):
            r.apply(one, crash=True)
        self.assertEqual((r.rows, r.cursor), ({}, one.start))
        r.sync()
        r.sync()
        r.apply(one)  # late duplicate, cursor must not roll back
        self.assertEqual((r.rows, r.cursor), ({UNKNOWN.key: ACCEPTED.public()}, two.end))
        self.assertEqual(c.counts, {"page": 1, "subscribe": 1, "read": 5})

    def test_origin_duplicate_conflict_stale_and_tombstone(self):
        c, r = self.core, self.reader
        r.open()
        c.publish("same", ACCEPTED)
        c.publish("same", ACCEPTED)
        c.publish("late", UNKNOWN)
        c.publish("same", LATE)  # distinct origin
        with self.assertRaisesRegex(Failure, "conflict"):
            c.publish("same", UNKNOWN)
        with self.assertRaisesRegex(Failure, "conflict"):
            c.publish("new", replace(ACCEPTED, summary="完成"))
        r.sync()
        r.sync()
        self.assertEqual(r.rows, {ACCEPTED.key: ACCEPTED.public(), LATE.key: LATE.public()})
        c.publish("remove", replace(ACCEPTED, rev=3, deleted=True))
        c.publish("old", ACCEPTED)
        r.sync()
        self.assertEqual(r.rows, {LATE.key: LATE.public()})
        self.assertEqual(r.pull().changes, ())

    def test_binding_and_cancel(self):
        c, r = self.core, self.reader
        r.open()
        self.assertEqual(c.subscribe(r.q, r.cursor, "open"), r.sub)
        for other in (Query(user="other"), Query(entry="Chat"), Query(term="C"),
                      Query(scope="other"), Query(profile="other"), Query(purpose="other")):
            with self.subTest(other=other), self.assertRaises(Failure):
                c.read(other, r.sub, r.cursor)
        with self.assertRaisesRegex(Failure, "conflict"):
            c.subscribe(r.q, c.page(r.q).cursor, "open")
        with self.assertRaisesRegex(Failure, "reset"):
            c.read(r.q, r.sub, "forged")
        c.publish("u", UNKNOWN)
        queued = r.pull()
        c.cancel(r.q, r.sub)
        c.cancel(r.q, r.sub)
        with self.assertRaisesRegex(Failure, "closed"):
            r.apply(queued)
        with self.assertRaisesRegex(Failure, "closed"):
            r.pull()
        self.assertFalse(r.rows)
        self.assertFalse(c.sent)

    def test_revoke_before_delivery_and_regrant(self):
        c, r = self.core, self.reader
        c.publish("u", UNKNOWN)
        r.open()
        c.publish("v", ACCEPTED)
        pending = r.pull()
        old = r.cursor
        c.invalidate()
        with self.assertRaisesRegex(Failure, "denied"):
            r.apply(pending)
        self.assertEqual((r.rows, r.cursor, r.applied), ({}, None, {}))
        with self.assertRaisesRegex(Failure, "denied"):
            c.page(r.q)
        c.permitted = True
        with self.assertRaises(Failure):
            c.subscribe(r.q, old, "again")
        r.open("again")
        self.assertEqual(r.rows, {ACCEPTED.key: ACCEPTED.public()})
        self.assertEqual(c.counts, {"page": 3, "subscribe": 3, "read": 1, "cancel": 1})

    def test_expiry_retention_and_unknown_version(self):
        for reason in ("expiry", "pruned", "version", "permission"):
            with self.subTest(reason=reason):
                c = Feed()
                r = Reader(c, self.scene)
                c.publish("d", DECISION)
                r.open()
                c.publish("b", LATE)
                if reason == "expiry":
                    c.now = c.until[r.cursor]
                elif reason == "pruned":
                    c.floor = len(c.log)
                elif reason == "version":
                    c.supported = False
                else:
                    c.now = c.grant_until
                with self.assertRaisesRegex(Failure, {"permission": "denied",
                                                      "version": "unsupported"}.get(reason, "reset")):
                    r.sync()
                self.assertEqual((r.rows, r.cursor), ({}, None))
                if reason in ("expiry", "pruned"):
                    r.open("rebuild")
                    self.assertEqual(r.rows, {LATE.key: LATE.public(), DECISION.key: DECISION.public()})
                self.assertEqual(c.calls, [])

    def test_link_removal_requires_pair_snapshot(self):
        c, r = self.core, self.reader
        left = Row(("T", "Chat", "a"), "assigned", "")
        right = Row(("T", "Chat", "b"), "related", "")
        c.publish("a1", left)
        c.publish("b1", right)
        r.open()
        move = dict(taskId="T", targetKind="Chat", revision=2, changeId="transfer")
        a = dict(move, targetId="a", eventId="a2")  # legacy notice lacks both fields
        b = dict(move, targetId="b", eventId="b2", linked=True)
        new = {left.key: replace(left, rev=2, summary="related"),
               right.key: replace(right, rev=2, summary="assigned")}
        with self.assertRaisesRegex(Failure, "reset"):
            c.link_commit([b, a], {right.key: new[right.key]})
        self.assertEqual(r.pull().changes, ())
        c.link_commit([a, b], new)
        c.link_notice(a, new)
        self.assertEqual(len(c.log), 4)
        batch = r.pull()
        self.assertEqual(len(batch.changes), 2)
        with self.assertRaisesRegex(Failure, "crash"):
            r.apply(batch, crash=True)
        self.assertEqual(r.rows, {left.key: left.public(), right.key: right.public()})
        r.sync()
        self.assertEqual(r.rows, {k: v.public() for k, v in new.items()})
        remove = dict(a, revision=3, eventId="a3", changeId="unlink", linked=False)
        c.link_notice(remove, {left.key: replace(left, rev=3, deleted=True)})
        r.sync()
        self.assertEqual(r.rows, {right.key: new[right.key].public()})

    def test_wait_disconnect_rule_replay(self):
        c, r = self.core, self.reader
        waiting = replace(UNKNOWN, key=("Run", "B1"), summary="B1 原工具等待")
        report = replace(LATE, key=("Delivery", "B2"), version="C", summary="C 版报告")
        lost = replace(waiting, rev=2, summary="交还结果未知")
        # B1 and B2 already exist. Only their owner can report a return attempt.
        c.publish("wait", waiting)
        r.open()
        c.publish("report", report)
        r.sync()
        c.publish("return-disconnected", lost)
        delayed = r.pull()
        c.publish("report", report)
        c.publish("return-disconnected", lost)
        r.sync()
        r.apply(delayed)
        rule = Row(("CoordinationProposal", "rule"), "交还待核对，不补送", "C")
        c.publish("rule-trigger", rule)
        c.publish("rule-trigger", rule)
        r.sync()
        self.assertEqual(r.pull().changes, ())
        self.assertEqual(r.rows, {v.key: v.public() for v in (lost, report, rule)})
        self.assertEqual(c.counts, {"page": 1, "subscribe": 1, "read": 5})

    def test_wrong_payload_and_reused_batch_fail_closed(self):
        c, r = self.core, self.reader
        r.open()
        c.publish("u", UNKNOWN)
        first = r.pull()
        r.apply(first)
        with self.assertRaisesRegex(Failure, "conflict"):
            r.apply(replace(first, more=True))
        self.assertFalse(r.rows)
        r.open("new")
        c.publish("a", ACCEPTED)
        second = r.pull()
        event, key, rev, _ = second.changes[0]
        with self.assertRaisesRegex(Failure, "conflict"):
            r.apply(replace(second, changes=((event, key, rev, LATE.public()),)))
        self.assertIsNone(r.cursor)

    def test_delayed_after_rebuild_and_paged_revocation(self):
        c, r = self.core, self.reader
        r.open()
        c.publish("d", DECISION)
        old = r.pull()
        c.publish("u", UNKNOWN)
        r.open("new")
        r.apply(old)
        self.assertEqual(len(r.rows), 2)
        page = c.page(r.q, limit=1).cursor
        with self.assertRaisesRegex(Failure, "reset"):
            c.page(r.q, page, limit=2)
        c.invalidate()
        with self.assertRaisesRegex(Failure, "denied"):
            c.page(r.q, page, limit=1)
        with self.assertRaisesRegex(Failure, "denied"):
            r.sync()
        self.assertFalse(r.rows)

    def test_exact_limit_and_two_subscriptions(self):
        c, r = self.core, self.reader
        for size in (0, -1, 101, True):
            with self.assertRaisesRegex(Failure, "invalid"):
                c.page(r.q, limit=size)
        r.open()
        second = Reader(c, self.scene)
        second.open("second")
        c.publish("d", DECISION)
        c.publish("a", ACCEPTED)
        first = r.pull()
        self.assertTrue(first.more)
        with self.assertRaisesRegex(Failure, "reset"):
            c.read(second.q, second.sub, first.end)
        r.apply(first)
        self.assertFalse(r.pull().more)
        r.sync()
        second.sync()
        second.sync()
        self.assertEqual(r.rows, second.rows)

    def test_contract(self):
        doc = json.loads(Path(__file__).with_name("contract.json").read_text())
        actions = {k: (v["effect"], v["permission"]) for k, v in doc["exports"].items()
                   if v["kind"] == "action"}
        self.assertEqual(actions, dict.fromkeys(("QueryView", "SubscribeView", "CancelView",
                                                "ReadViewChanges", "RebuildView"), ("read", "read")))
        self.assertEqual(set(doc["imports"]), set("chat harness execution project coordination files delivery".split()))
        self.assertEqual(doc["exports"]["ViewChanged"]["fields"]["revision"], "integer")
        self.assertEqual(set(doc["imports"]["project"]["TaskLinkChanged"]["fields"]),
                         {"eventId", "changeId", "revision", "taskId", "targetKind", "targetId"})
        self.assertEqual(doc["exports"]["Cursor"]["fields"]["expiresAt"], "timestamp")


def check_sources():
    """Read committed tables only. No fetch, worktree checkout or peer code."""
    sha = "9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0"
    env = dict(os.environ, GIT_ALLOW_PROTOCOL="", GIT_NO_LAZY_FETCH="1")

    def table(file, prefix):
        raw = subprocess.check_output(
            ["git", "show", f"{sha}:design/api/v0.1/{file}.md"],
            cwd=Path(__file__).resolve().parent, env=env, text=True)
        return [[v.strip() for v in line.strip("|").split("|")]
                for line in raw.splitlines() if line.startswith(prefix)]

    expected = [
        ("ready", 1, 0, "reply"), ("loading", 0, 0, "blocked"),
        ("empty", 0, 0, "blocked"), ("offline", 0, 0, "blocked"),
        ("denied", 0, 0, "blocked"), ("not-sent", 0, 0, "not-sent"),
        ("unknown", 1, 2, "accepted"), ("revoked", 1, 0, "unknown"),
        ("expired", 1, 0, "unknown"), ("accepted", 1, 0, "accepted"),
    ]
    rows = table("SCENARIOS", "| chat.")
    observed = [(r[0], int(r[6]), int(r[7]), r[8], r[10:]) for r in rows]
    unittest.TestCase().assertEqual(observed, [
        ("chat." + key, sent, queries, result, ["—", "—"])
        for key, sent, queries, result in expected])
    for name, route, runs in (("原工具等待", "B1 原工具", "2"),
                              ("交还结果未知", "待核对", "2"),
                              ("已授权规则重复触发", "B3 新派发", "3")):
        unittest.TestCase().assertEqual(table("COORDINATION", "| " + name + " |"),
                                        [[name, "1", "2", "1", route, runs]])
    print("#38: 10 chat scenarios and 3 independent return cases matched")


if __name__ == "__main__":
    if "--sources" in sys.argv:
        sys.argv.remove("--sources")
        check_sources()
    unittest.main(verbosity=2)
