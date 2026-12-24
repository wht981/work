"""Trusted single-writer simulation model for the #65 fault simulator.

Synthetic in-memory fixture. No I/O, no wall clock, no network and no external
dependencies. Logical ticks stand in for time. It consumes only fixed
synthetic rows derived from the mainline candidate samples in
design/api/domains/ (events, delivery, execution, project). It does not
define production types and never calls real accounts, models or adapters.

The `bugs` parameter deliberately enables one broken behavior at a time so
the negative tests can prove the scenario checkers catch it.
"""
import hashlib
from collections import Counter
from dataclasses import dataclass, replace

DEFAULT_SEED = 20261224

SOURCES = {
    "mainline": "2dc0a7a1abc7082fca297cbef78d294ba8e339fb",
    "designBaseline": "9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0",
    "domains": ["events", "delivery", "execution", "project"],
}

ARCHIVE = "archive-local"

# Event-envelope field names differ across the candidate domains. This table
# records, per event kind, the identity field and the timestamp field exactly
# as exported by design/api/domains/*/contract.json (chat-style events have
# no timestamp at all). The unittest suite re-checks the table against those
# contract files; the normalized output below is an internal replay identity
# and is not a production public type.
ENVELOPE_MAP = {
    "ViewChanged": ("events", "id", None),
    "ChatChanged": ("chat", "eventId", None),
    "MessageSaved": ("chat", "eventId", None),
    "CheckpointSaved": ("chat", "eventId", None),
    "SessionAvailabilityChanged": ("harness", "eventId", None),
    "HarnessCapabilitiesChanged": ("harness", "eventId", None),
    "SessionBound": ("harness", "eventId", None),
    "RunChanged": ("execution", "eventId", "occurredAt"),
    "ReceiptRecorded": ("execution", "eventId", "occurredAt"),
    "ExecutionGrantChanged": ("execution", "eventId", "occurredAt"),
    "RunApprovalChanged": ("execution", "eventId", "occurredAt"),
    "RunStopChanged": ("execution", "eventId", "occurredAt"),
    "ToolReturnChanged": ("execution", "eventId", "occurredAt"),
    "ProjectChanged": ("project", "eventId", None),
    "GoalCreated": ("project", "eventId", None),
    "TaskChanged": ("project", "eventId", None),
    "TaskLinkChanged": ("project", "eventId", "at"),
    "DirectorChanged": ("coordination", "eventId", "at"),
    "InvitationChanged": ("coordination", "eventId", "at"),
    "CoordinationChanged": ("coordination", "eventId", "at"),
    "ParticipantChanged": ("coordination", "eventId", "at"),
    "SourceChanged": ("files", "eventId", "at"),
    "MaterialVersionObserved": ("files", "eventId", "at"),
    "ReferenceChanged": ("files", "eventId", "at"),
    "LocationChanged": ("files", "eventId", "at"),
    "GitObserved": ("files", "eventId", "at"),
    "DeliveryChanged": ("delivery", "eventId", "recordedAt"),
    "EvidenceChanged": ("delivery", "eventId", "recordedAt"),
    "DecisionPointChanged": ("delivery", "eventId", "recordedAt"),
    "DecisionRecorded": ("delivery", "eventId", "recordedAt"),
}

TERMINAL_RUN_STATES = ("succeeded", "failed", "interrupted", "not_sent")


class Failure(Exception):
    """Expected rejection inside the simulation (denied, reset, gap, ...)."""


@dataclass(frozen=True)
class ViewSpec:
    entry: str = "Task"
    term: str = ""
    user: str = "reader"
    profile: str = "local"
    scope: str = "design"
    purpose: str = "review"


@dataclass(frozen=True)
class Grant:
    scope: str
    expires_at: int
    epoch: int
    revoked: bool = False
    spent: bool = False


@dataclass(frozen=True)
class Row:
    key: tuple
    summary: str
    version: str = ""
    revision: int = 1
    updated: int = 1
    audience: tuple = ("Chat", "Task", "Director")
    deleted: bool = False
    summary_visible: bool = True

    def label(self):
        return ":".join(str(part) for part in self.key)

    def visible(self, q):
        return not self.deleted and q.entry in self.audience and q.term in self.public().summary

    def public(self):
        return replace(self, audience=(),
                       summary=self.summary if self.summary_visible else "",
                       summary_visible=True)


@dataclass(frozen=True)
class Page:
    rows: tuple
    cursor: str
    kind: str


@dataclass(frozen=True)
class Batch:
    sub: str
    start: str
    end: str
    changes: tuple
    more: bool


@dataclass(frozen=True)
class Run:
    id: str
    request_id: str
    target_id: str
    target_version: str
    state: str = "unknown"
    revision: int = 1


@dataclass(frozen=True)
class Delivery:
    id: str
    version: str
    target_id: str
    criterion: str
    revision: int = 1


@dataclass(frozen=True)
class DecisionPoint:
    id: str
    delivery_id: str
    target_id: str
    version: str
    criterion: str
    method: str
    state: str = "pending"
    revision: int = 1
    decision_id: object = None


@dataclass(frozen=True)
class NormalizedEnvelope:
    """Internal replay identity derived from one source event envelope.

    Fixture-local representation only; it must never be presented as a
    production public type.
    """

    archive: str
    source: str
    account: str
    event_id: str
    revision: int
    occurred: object  # synthetic tick or None when the source has no timestamp


def normalize_event(kind, account, raw, archive=ARCHIVE):
    if kind not in ENVELOPE_MAP:
        raise Failure("unsupported")
    source, id_field, time_field = ENVELOPE_MAP[kind]
    event_id = raw.get(id_field)
    if not event_id:
        raise Failure("envelope-missing-id")
    return NormalizedEnvelope(archive, source, account, event_id,
                              raw.get("revision", 0), raw.get(time_field))


@dataclass(frozen=True)
class Evidence:
    id: str
    report_id: str
    target_id: str
    version: str
    criterion: str
    method: str
    finding: str
    revision: int = 1


@dataclass(frozen=True)
class Link:
    task_id: str
    target_kind: str
    target_id: str
    mark: str
    revision: int
    deleted: bool = False

    @property
    def pair(self):
        return (self.task_id, self.target_kind, self.target_id)


class Core:
    """One trusted in-memory writer. Ticks are synthetic."""

    def __init__(self, bugs=()):
        self.bugs = frozenset(bugs)
        self.now = 0
        self.epoch = 1
        self.log = []
        self.transaction_end = {}
        self.seen = {}
        self.current = {}
        self.projected = {}
        self.floor = 0
        self.grants = {}
        self.tokens = {}
        self.until = {}
        self.subs = {}
        self.requests = {}
        self.sent = {}
        self.paused = set()
        self.counts = Counter()
        self.rejections = []
        self.quarantine = []
        self.runs = {}
        self.run_requests = {}
        self.receipts = {}
        self.receipt_events = {}
        self.deliveries = {}
        self.evidences = {}
        self.evidence_requests = {}
        self.points = {}
        self.decisions = []
        self.decision_requests = {}
        self.links = {}
        self._run_seq = 0
        self.epoch_changes = []

    # ---- rejections -------------------------------------------------

    def reject(self, op, reason):
        self.rejections.append(f"{op}:{reason}")
        raise Failure(reason)

    # ---- grants -----------------------------------------------------

    def grant(self, scope, ttl):
        self.grants[scope] = Grant(scope, self.now + ttl, self.epoch)

    def revoke(self, scope):
        grant = self.grants.get(scope)
        if grant:
            self.grants[scope] = replace(grant, revoked=True)
        if scope == "view":
            self._drop_handles()

    def rotate_epoch(self, kind="connection"):
        # Service instance / protocol / connection generation change: every
        # handle, cursor and pending reply from the old generation becomes
        # invalid. `kind` only records what was rotated.
        self.epoch += 1
        self.epoch_changes.append({"epoch": self.epoch, "kind": kind, "at": self.now})
        self._drop_handles()

    def _drop_handles(self):
        self.tokens.clear()
        self.subs.clear()
        self.sent.clear()
        self.requests.clear()
        self.paused.clear()

    def _granted(self, scope):
        grant = self.grants.get(scope)
        if not grant or self.now >= grant.expires_at or grant.epoch != self.epoch:
            return False
        if grant.revoked and "read-after-revoke" not in self.bugs:
            return False
        return True

    def check(self, q=None, scope="view"):
        if not self._granted(scope):
            self.reject("check", "denied")
        if scope == "view" and q is not None:
            if (q.user, q.profile, q.scope, q.purpose) != ("reader", "local", "design", "review") \
                    or q.entry not in ("Chat", "Task", "Director"):
                self.reject("check", "denied")

    # ---- view rows: trusted owner publish path -----------------------

    def publish(self, event_id, row, source=None, account="local", epoch=None):
        # Dedup key is the composite (archive, source, account, eventId).
        if epoch is not None and epoch != self.epoch:
            self.rejections.append("publish:old-epoch")
            return False
        origin = (ARCHIVE, source or row.key[0], account, event_id)
        if origin in self.seen:
            if self.seen[origin] != row:
                self._quarantine(origin, "same-event-different-content")
                self.rejections.append("publish:conflict")
            return False
        old = self.current.get(row.key)
        if old and old.revision == row.revision and old != row:
            self._quarantine(origin, "same-revision-different-content")
            self.rejections.append("publish:conflict")
            return False
        self.seen[origin] = row
        if old and row.revision < old.revision:
            return False  # stale event never regresses or resurrects a row
        self.current[row.key] = row
        visible = self.projected.get(row.key)
        if (visible and not visible.summary_visible and not row.summary_visible
                and replace(visible, revision=row.revision, updated=row.updated,
                            summary=row.summary) == row):
            return True  # private-only edit moves no visible row
        self.projected[row.key] = row
        self.log.append((origin, visible, row))
        self.transaction_end.setdefault(len(self.log), len(self.log))
        return True

    def publish_envelope(self, envelope, row):
        """Publish through a normalized source envelope (composite dedup key).

        A foreign archive is rejected explicitly at the entry point instead of
        being silently folded into the local dedup namespace.
        """
        if envelope.archive != ARCHIVE and "fold-foreign-archive" not in self.bugs:
            self.reject("publish_envelope", "foreign-archive")
        return self.publish(envelope.event_id, row, source=envelope.source,
                            account=envelope.account)

    # ---- cursors, pages, subscriptions -------------------------------

    def _token(self, q, kind, offset, rest=(), limit=None):
        key = f"t{len(self.until)}"
        self.tokens[key] = (q, self.epoch, kind, offset, rest, limit)
        self.until[key] = min(self.now + 10, self.grants["view"].expires_at)
        return key

    def resolve(self, q, key, kind):
        self.check(q, "view")
        token = self.tokens.get(key)
        if (not token or token[:3] != (q, self.epoch, kind)
                or self.now >= self.until[key] or token[3] < self.floor):
            self.reject("resolve", "reset")
        return token[3:]

    def page(self, q, cursor=None, limit=2):
        self.counts["pages"] += 1
        self.check(q, "view")
        if type(limit) is not int or not 1 <= limit <= 100:
            self.reject("page", "invalid")
        if cursor is None:
            cut = len(self.log)
            rows = tuple(sorted((v.public() for v in self.projected.values() if v.visible(q)),
                                key=lambda v: (-v.updated, v.key)))
        else:
            cut, rows, size = self.resolve(q, cursor, "page")
            if size != limit:
                self.reject("page", "reset")
        if len(rows) > limit:
            return Page(rows[:limit], self._token(q, "page", cut, rows[limit:], limit), "page")
        return Page(rows, self._token(q, "change", cut), "change")

    def subscribe(self, q, cursor, request):
        self.counts["subscribes"] += 1
        self.resolve(q, cursor, "change")
        key = (q.user, request)
        if key in self.requests:
            spec, sub = self.requests[key]
            if spec != (q, cursor):
                self.reject("subscribe", "conflict")
            self.live(q, sub)
            return sub
        sub = f"s{self.epoch}-{len(self.requests)}"
        self.requests[key] = ((q, cursor), sub)
        self.subs[sub] = (q, {cursor})
        return sub

    def live(self, q, sub):
        self.check(q, "view")
        if sub not in self.subs or self.subs[sub][0] != q:
            self.reject("live", "closed")

    def cancel(self, q, sub):
        self.counts["cancels"] += 1
        if sub in self.subs and self.subs[sub][0] == q:
            del self.subs[sub]
            self.paused.discard(sub)
            self.sent = {k: v for k, v in self.sent.items() if k[0] != sub}

    def pause(self, sub):
        # Simulated disconnect: delivery halts but the subscription and the
        # last successfully applied cursor survive.
        if sub in self.subs:
            self.paused.add(sub)

    def resume(self, q, sub, cursor):
        self.check(q, "view")
        if sub not in self.subs or self.subs[sub][0] != q:
            self.reject("resume", "closed")
        if cursor not in self.subs[sub][1]:
            self.reject("resume", "reset")
        self.paused.discard(sub)

    def read(self, q, sub, cursor):
        self.counts["batch_reads"] += 1
        self.live(q, sub)
        if sub in self.paused:
            self.reject("read", "paused")
        cut, _, _ = self.resolve(q, cursor, "change")
        if cursor not in self.subs[sub][1]:
            self.reject("read", "reset")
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
            changes.append((origin, new.key, new.revision, value))
        if not changes:
            return Batch(sub, cursor, cursor, (), False)
        end = self._token(q, "change", end_offset)
        self.subs[sub][1].add(end)
        batch = Batch(sub, cursor, end, tuple(changes), more)
        self.sent[sub, cursor] = batch
        return batch

    # ---- execution: runs, receipts, reconciliation -------------------

    def submit_run(self, request_id, target_id, target_version):
        self.check(None, "execute")
        if request_id in self.run_requests:
            tgt, ver, run_id = self.run_requests[request_id]
            if (tgt, ver) != (target_id, target_version):
                self.reject("submit_run", "conflict")
            return self.runs[run_id]
        if self.grants["execute"].spent:
            self.reject("submit_run", "spent")
        self._run_seq += 1
        run = Run(id=f"run-{self._run_seq}", request_id=request_id,
                  target_id=target_id, target_version=target_version)
        self.runs[run.id] = run
        self.run_requests[request_id] = (target_id, target_version, run.id)
        self.grants["execute"] = replace(self.grants["execute"], spent=True)
        self.counts["dispatches"] += 1
        self.publish(f"submit-{run.id}",
                     Row(("Run", run.id), f"尝试 {run.id} unknown", target_version,
                         run.revision, self.now))
        return run

    def reconcile_run(self, run_id):
        self.check(None, "query")
        run = self.runs.get(run_id)
        if not run:
            # Unknown attribution means zero external queries
            # (execution README:68); the count only covers real queries.
            self.reject("reconcile_run", "not-found")
        self.counts["external_queries"] += 1
        return run

    def _quarantine(self, origin, reason, receipt=None):
        # Quarantine entries are deduplicated: redelivering an isolated
        # event never inflates the list with identical copies.
        entry = {"origin": list(origin), "reason": reason}
        if receipt is not None:
            entry["receipt"] = receipt
        if entry not in self.quarantine:
            self.quarantine.append(entry)

    def record_receipt(self, receipt_id, run_id, source, event_id, kind,
                       run_revision, observed, epoch=None):
        if epoch is not None and epoch != self.epoch:
            self.rejections.append("record_receipt:old-epoch")
            return None
        origin = (ARCHIVE, source, "local", event_id)
        # The compared content is the full immutable fact, including the
        # source-side observation time (delivery README:53).
        content = (receipt_id, run_id, kind, run_revision, observed)
        if origin in self.receipt_events:
            if self.receipt_events[origin] != content:
                self._quarantine(origin, "receipt-conflict")
                self.rejections.append("record_receipt:conflict")
            return None
        run = self.runs.get(run_id)
        if not run:
            # Unknown attribution is quarantined for adjudication
            # (execution README:81) without consuming the dedup key: a
            # redelivery after the run is registered still applies, and a
            # redelivery before that dedups the quarantine entry.
            self._quarantine(origin, "unknown-run", receipt={
                "id": receipt_id, "runId": run_id, "kind": kind,
                "runRevision": run_revision, "observedAt": observed})
            self.rejections.append("record_receipt:unknown-run")
            return None
        self.receipt_events[origin] = content
        terminal = run.state in TERMINAL_RUN_STATES
        contradiction = (
            (kind == "not_sent" and run.state not in ("unknown", "not_sent"))
            or (run.state == "not_sent" and kind != "not_sent"))
        if contradiction and "overwrite-contradiction" not in self.bugs:
            # A not_sent proof against an accepted/terminal run, or an
            # acceptance or outcome proof against a not_sent run
            # (未发后收到受理, execution README:81), contradicts the
            # recorded outcome: it is isolated for adjudication and never
            # overwrites the run or bumps the protected revision. A
            # corroborating not_sent against an already not_sent run is no
            # contradiction: it falls through to the terminal no-op below.
            self._quarantine(origin, "contradictory-receipt")
            self.rejections.append("record_receipt:contradiction")
            return None
        if terminal:
            self.rejections.append("record_receipt:terminal")
            return None
        if run_revision != run.revision:
            self.rejections.append("record_receipt:stale-revision")
            return None
        state = run.state
        if kind == "accepted":
            state = "accepted"
        elif kind in ("succeeded", "failed", "interrupted"):
            state = kind
        elif kind == "not_sent" and run.state == "unknown":
            state = "not_sent"
        # "progress" never changes the acceptance fact.
        new_run = replace(run, state=state, revision=run.revision + 1)
        self.runs[run_id] = new_run
        self.receipts[receipt_id] = {
            "id": receipt_id, "runId": run_id, "kind": kind,
            "targetVersion": run.target_version, "runRevision": run_revision,
            "observedAt": observed,
        }
        self.publish(f"receipt-{receipt_id}",
                     Row(("Run", run_id), f"尝试 {run_id} {state}", run.target_version,
                         new_run.revision, observed))
        return receipt_id

    # ---- delivery: evidence and decisions ----------------------------

    def register_delivery(self, delivery_id, version, target_id, criterion,
                          method):
        # Trusted fixture seeding of an already recorded delivery plus its
        # decision point; both start at revision 1. The point freezes the
        # criterion and the required verification method.
        self.deliveries[delivery_id] = Delivery(delivery_id, version, target_id, criterion)
        point_id = f"point-{delivery_id}"
        self.points[point_id] = DecisionPoint(point_id, delivery_id, target_id,
                                              version, criterion, method)
        self.publish(f"delivery-{delivery_id}",
                     Row(("Delivery", delivery_id), f"交付 {delivery_id} {version}",
                         version, 1, self.now))
        return point_id

    def link_evidence(self, request_id, evidence_id, report_id, delivery_id,
                      expected_revision, target_id, version, criterion, method, finding):
        self.check(None, "evidence")
        if request_id in self.evidence_requests:
            if self.evidence_requests[request_id] != evidence_id:
                self.reject("link_evidence", "conflict")
            return self.evidences[evidence_id]
        delivery = self.deliveries.get(delivery_id)
        if not delivery:
            self.reject("link_evidence", "not-found")
        if delivery.revision != expected_revision:
            self.reject("link_evidence", "revision-conflict")
        if target_id != delivery.target_id:
            self.reject("link_evidence", "wrong-target")
        if version != delivery.version:
            self.reject("link_evidence", "wrong-evidence")
        # The candidate Evidence record has no deliveryId field; the
        # EvidenceChanged envelope carries it. This fixture keeps the
        # association through the LinkEvidence input plus the delivery
        # registry, never through a field on the evidence itself.
        evidence = Evidence(evidence_id, report_id, target_id,
                            version, criterion, method, finding)
        self.evidences[evidence_id] = evidence
        self.evidence_requests[request_id] = evidence_id
        self.deliveries[delivery_id] = replace(delivery, revision=delivery.revision + 1)
        self.counts["evidence_writes"] += 1
        self.publish(f"evidence-{evidence_id}",
                     Row(("Evidence", evidence_id),
                         f"{method}:{finding} {target_id}@{version}/{criterion}",
                         version, 1, self.now))
        return evidence

    def record_decision(self, request_id, point_id, expected_revision, action,
                        evidence_ids, reason="", supersedes_ids=None):
        self.check(None, "evidence")
        if type(action) is not str or type(reason) is not str \
                or type(evidence_ids) not in (list, tuple) \
                or any(type(item) is not str for item in evidence_ids) \
                or (supersedes_ids is not None
                    and (type(supersedes_ids) not in (list, tuple)
                         or any(type(item) is not str
                                for item in supersedes_ids))):
            # Malformed argument types are a controlled rejection, never an
            # uncaught TypeError.
            self.reject("record_decision", "invalid")
        frozen = (point_id, action, tuple(evidence_ids), reason,
                  tuple(supersedes_ids or ()))
        if request_id in self.decision_requests:
            # Idempotent replay of the same request returns the original
            # outcome; only a changed payload is a conflict.
            if self.decision_requests[request_id] != frozen:
                self.reject("record_decision", "conflict")
            return self.points[point_id]
        point = self.points.get(point_id)
        if not point:
            self.reject("record_decision", "not-found")
        if point.revision != expected_revision:
            self.reject("record_decision", "revision-conflict")
        terminal = point.state in ("accepted", "returned")
        if supersedes_ids:
            # Explicit correction: only against a terminal point, naming its
            # current decision, and the re-judgement must change conclusion
            # or basis.
            if not terminal or point.decision_id is None \
                    or list(supersedes_ids) != [point.decision_id]:
                self.reject("record_decision", "correction-required")
            if action not in ("accept", "return"):
                self.reject("record_decision", "invalid")
            if point.state == "returned" and action == "return":
                # 已退回不能再次退回 (delivery README:83).
                self.reject("record_decision", "closed")
            previous = self.decisions[int(point.decision_id.split("-")[1]) - 1]
            current_action = {"accepted": "accept", "returned": "return"}[point.state]
            if action == current_action \
                    and tuple(evidence_ids) == tuple(previous["evidenceIds"]):
                self.reject("record_decision", "invalid")
        else:
            # Terminal points have no normal decision actions at all.
            if terminal:
                if "reopen-terminal" not in self.bugs:
                    self.reject("record_decision", "closed")
                allowed = ("accept", "return", "defer")  # injected: reopened
            else:
                allowed = {"pending": ("accept", "return", "defer"),
                           "deferred": ("resume", "return")}[point.state]
            if action not in allowed:
                self.reject("record_decision", "invalid")
        if (action == "return" or supersedes_ids) and not reason.strip() \
                and "blank-reason" not in self.bugs:
            # Returns need a concrete reason, and so does every correction
            # (delivery README:83); a plain non-correction accept does not.
            self.reject("record_decision", "invalid")
        if action == "accept" and "cross-target-evidence" not in self.bugs:
            # Acceptance requires positive supporting evidence for the
            # selected criterion; an empty basis can never pass.
            if not evidence_ids and "empty-basis" not in self.bugs:
                self.reject("record_decision", "no-support")
            for evidence_id in evidence_ids:
                evidence = self.evidences.get(evidence_id)
                if (not evidence or evidence.target_id != point.target_id
                        or evidence.version != point.version
                        or evidence.criterion != point.criterion
                        or evidence.method != point.method
                        or evidence.finding != "pass"):
                    self.reject("record_decision", "no-support")
        decision_id = f"dec-{len(self.decisions) + 1}"
        state = {"accept": "accepted", "return": "returned",
                 "defer": "deferred", "resume": "pending"}[action]
        self.decisions.append({"id": decision_id, "requestId": request_id,
                               "pointId": point_id, "action": action,
                               "evidenceIds": list(evidence_ids),
                               "reason": reason,
                               "supersedesId": (supersedes_ids or [None])[0]})
        self.decision_requests[request_id] = frozen
        self.points[point_id] = replace(
            point, state=state, revision=point.revision + 1,
            decision_id=None if action in ("defer", "resume") else decision_id)
        self.counts["decision_writes"] += 1
        self.publish(f"decision-{request_id}",
                     Row(("Decision", point_id),
                         f"{action} {point.target_id}@{point.version}/{point.criterion}",
                         point.version, point.revision + 1, self.now))
        return self.points[point_id]

    # ---- project: task links -----------------------------------------

    def _link_row(self, link):
        return Row(("TaskLink", link.task_id, link.target_kind, link.target_id),
                   link.mark, "", link.revision, self.now, deleted=link.deleted)

    def seed_link(self, link):
        self.links[link.pair] = link
        self.publish(f"seed-{link.task_id}-{link.target_kind}-{link.target_id}",
                     self._link_row(link))

    LINK_NOTICE_FIELDS = ("taskId", "targetKind", "targetId", "eventId",
                          "revision")

    def link_notice(self, notice, snapshot):
        # A TaskLinkChanged event only triggers an authorized re-read of the
        # exact pair. Missing linked/mark never implies unbind; the snapshot
        # decides. A changeId shared by a transfer never merges the two ends.
        strings = ("taskId", "targetKind", "targetId", "eventId")
        if type(notice) is not dict or type(snapshot) is not dict \
                or any(field not in notice for field in self.LINK_NOTICE_FIELDS) \
                or any(type(notice[field]) is not str for field in strings) \
                or type(notice["revision"]) is not int:
            # Missing or mistyped required fields are a controlled
            # rejection (events README:88), never an uncaught KeyError.
            self.reject("link_notice", "unsupported")
        pair = (notice["taskId"], notice["targetKind"], notice["targetId"])
        fact = snapshot.get(pair)
        if not fact or fact.pair != pair or fact.revision < notice["revision"]:
            self.reject("link_notice", "reset")
        if "infer-unbind" in self.bugs and "linked" not in notice and "mark" not in notice:
            fact = replace(fact, deleted=True)  # BUG under test
        # The registry only advances when the event is actually applied;
        # dedup, conflict quarantine and stale events leave it untouched.
        # Since registry and row revision advance together on every applied
        # event, publish's stale guard is also the registry anti-regression
        # guard (project README:45): a stale snapshot can never roll the
        # pair back, and a replayed event is an idempotent no-op.
        applied = self.publish(notice["eventId"], self._link_row(fact))
        if applied:
            self.links[pair] = fact
        return applied

    def link_commit(self, notices, snapshot):
        # All ends of a transfer commit together or not at all.
        if type(notices) not in (list, tuple):
            self.reject("link_commit", "unsupported")
        cut = len(self.log)
        state = (self.current.copy(), self.seen.copy(), self.projected.copy(),
                 dict(self.links))
        try:
            for notice in notices:
                rejected = len(self.rejections)
                self.link_notice(notice, snapshot)
                if len(self.rejections) > rejected:
                    # A quarantined conflict in any end fails the whole
                    # batch; the conflict record itself is kept.
                    raise Failure("conflict")
        except Failure:
            self.current, self.seen, self.projected, self.links = state
            del self.log[cut:]
            for offset in list(self.transaction_end):
                if offset > cut:
                    del self.transaction_end[offset]
            raise
        for offset in range(cut + 1, len(self.log) + 1):
            self.transaction_end[offset] = len(self.log)


class Reader:
    """Untrusted view client. Applies batches with dedup and crash safety."""

    def __init__(self, core, q=ViewSpec()):
        self.c, self.q = core, q
        self.rows, self.revisions, self.applied = {}, {}, {}
        self.cursor = self.sub = None
        self.position = -1
        self.max_position = -1

    def clear(self):
        if self.sub:
            self.c.cancel(self.q, self.sub)
        self.rows, self.revisions, self.applied = {}, {}, {}
        self.cursor = self.sub = None
        self.position = -1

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
        self.revisions = {row.key: row.revision for row in rows}
        self.cursor = cursor
        self.position = self.c.tokens[cursor][3]
        self.max_position = self.position

    def pull(self):
        return self.c.read(self.q, self.sub, self.cursor)

    def resume(self):
        self.c.resume(self.q, self.sub, self.cursor)

    def apply(self, batch, crash=False):
        if batch.sub != self.sub:
            return  # delayed batch from a replaced subscription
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
            end_offset = self.c.resolve(self.q, batch.end, "change")[0]
            rows, revisions = self.rows.copy(), self.revisions.copy()
            for _, key, rev, value in batch.changes:
                if rev <= revisions.get(key, 0):
                    raise Failure("conflict")
                if value is None:
                    rows.pop(key, None)
                elif (key, rev) == (value.key, value.revision):
                    rows[key] = value
                else:
                    raise Failure("conflict")
                revisions[key] = rev
            if crash:
                raise Failure("crash")  # staged commit discarded
            if "partial-write" in self.c.bugs:
                # BUG under test: rows committed without cursor and position.
                self.rows, self.revisions = rows, revisions
            else:
                self.rows, self.revisions, self.cursor = rows, revisions, batch.end
                self.position = end_offset
                self.max_position = max(self.max_position, end_offset)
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

    def sync_all(self):
        while True:
            batch = self.pull()
            if not batch.changes:
                if batch.end != batch.start or batch.more:
                    raise Failure("reset")
                return
            self.apply(batch)


def replay_expected(core, offset, q):
    """Ground truth: rows a reader must hold after applying up to offset."""
    rows = {}
    for _, old, new in core.log[:offset]:
        if new.visible(q):
            rows[new.key] = new.public()
        elif old and old.visible(q):
            rows.pop(old.key, None)
    return rows


def verify_reader(core, reader):
    """Consistency checker: rows, revisions, cursor and log position agree."""
    problems = []
    if reader.cursor is None:
        if reader.rows or reader.revisions:
            problems.append("cleared-reader-kept-rows")
        return problems
    token = core.tokens.get(reader.cursor)
    if not token:
        problems.append("cursor-unknown")
        return problems
    offset = token[3]
    expected = replay_expected(core, offset, reader.q)
    if reader.rows != expected:
        problems.append("rows-mismatch")
    # Revisions may keep tombstone upper bounds for removed rows; visible
    # rows must always match the ground truth revision.
    visible_revisions = {key: reader.revisions.get(key) for key in expected}
    if visible_revisions != {key: row.revision for key, row in expected.items()}:
        problems.append("revisions-mismatch")
    if reader.position != offset:
        problems.append("cursor-position-mismatch")
    return problems
