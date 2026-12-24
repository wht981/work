"""Synthetic chat, draft, session and harness-routing model for #64.

All data is replaceable fixture input, not production types. Field names follow
the candidate contracts cited in fixtures.json (issues #38/#41/#42/#43). No I/O,
no clock, no randomness: the same scripted steps always produce the same state.
"""
from dataclasses import dataclass, replace
import math

FAULTS = ("foreign-receipt", "receipt-clears-draft", "auto-resend",
          "stale-catalog", "revoked-query")


@dataclass(frozen=True)
class Scene:
    """One draft editing surface. anchor/focus are UTF-16 code-unit offsets."""
    text: str = "先核对两行"
    anchor: int = 5
    focus: int = 1
    scroll: int = 38
    area: str = "draft"
    refs: tuple = ("C:2-3",)
    material: str = "paper"
    version: str = "C"
    position: str = "p7"

    def valid(self):
        data = self.text.encode("utf-16-le")
        for offset in (self.anchor, self.focus):
            if type(offset) is not int or not 0 <= offset <= len(data) // 2:
                return False
            try:
                data[:2 * offset].decode("utf-16-le")
            except UnicodeDecodeError:
                return False
        return (type(self.scroll) in (int, float)
                and math.isfinite(self.scroll) and self.scroll >= 0
                and self.area in ("draft", "material"))


class Archive:
    """One current draft per chat plus immutable checkpoint history.

    Fixture-local rule for the draft-creation gap in the candidate contract:
    the first open of a chat allocates a stable draftId, idempotently; only an
    explicit save creates a revision. SaveCheckpoint requires that draftId.
    """
    def __init__(self):
        self.history = {}
        self.writes = {}
        self.drafts = {}

    def allocate(self, chat):
        if chat not in self.drafts:
            self.drafts[chat] = "D%d" % (len(self.drafts) + 1)
        return self.drafts[chat]

    def save(self, key, chat, draft, expected, scene, allowed=True):
        if not allowed:
            return "denied"
        args = (chat, draft, expected, scene)
        if key in self.writes:
            return expected + 1 if self.writes[key] == args else "conflict"
        if not draft or self.drafts.get(chat) != draft:
            return "invalid"
        history = self.history.get(chat, [])
        if expected != len(history):
            return "stale"
        if not scene.valid():
            return "invalid"
        self.history.setdefault(chat, []).append(scene)
        self.writes[key] = args
        return expected + 1

    def restore(self, chat, revision, source, dirty=False):
        history = self.history.get(chat, [])
        if not 1 <= revision <= len(history):
            return "missing", None
        scene = history[revision - 1]
        if dirty or revision != len(history):
            return "preview", scene
        if source != (scene.material, scene.version):
            return "relocate", replace(scene, position=None, area="draft")
        return "restore", scene


@dataclass(frozen=True)
class Choice:
    """One immutable target selection for the next message of one chat."""
    chat: str = "W"
    selection: int = 1
    harness: str = "A"
    source: str = "vendorA"
    account: str = "acct1"
    profile: str = "prof1"
    generation: int = 3
    model: str = "m7"

    def key(self, thread):
        return (self.source, self.account, self.profile, thread)


class Composer:
    """Editor state for one chat: scene, current choice and capability catalog."""
    def __init__(self, chat="W", chat_capability=True, faults=()):
        self.chat_capability = chat_capability
        self.faults = frozenset(faults)
        self.scene = Scene()
        self.choice = Choice(chat=chat)
        self.catalog = None

    def switch(self, harness, model, **scope):
        self.choice = replace(self.choice, selection=self.choice.selection + 1,
                              harness=harness, model=model, **scope)
        self.catalog = None
        return self.choice

    def receive(self, choice, models, now=1, expiry=5, complete=True, revision=1):
        # Rejections are pure drops: they never clear or overwrite the live
        # catalog. revision mirrors HarnessCapabilities.revision and decides
        # freshness within one selection; expiry is only the TTL of a single
        # response and never orders revisions.
        if choice != self.choice and "stale-catalog" not in self.faults:
            return False
        if not self.chat_capability or now >= expiry or not complete:
            return False
        if self.catalog is not None:
            held_choice, _, _, held_revision = self.catalog
            if choice == held_choice and revision <= held_revision:
                return False
        self.catalog = (choice, models, expiry, revision)
        return True

    def ready(self, now=1):
        if not self.catalog:
            return False
        choice, models, expiry, _ = self.catalog
        return choice == self.choice and now < expiry and self.choice.model in models


@dataclass(frozen=True)
class Binding:
    """Frozen submission inputs. The original attempt outlives UI changes."""
    request: str
    target: Choice
    text: str
    refs: tuple
    message: str = "M1"
    message_revision: int = 1
    run: str = "T1"
    version: str = "B"
    thread: str = "a7"


@dataclass(frozen=True)
class Proof:
    """One synthetic receipt observation from a harness."""
    binding: Binding
    revision: int
    evidence: str


class Trace:
    """Ledger of one submission. Counters are observations, not transport."""
    def __init__(self, faults=()):
        self.faults = frozenset(faults)
        self.calls = []
        self.original = None
        self.state = "blocked"
        self.writer = False
        self.checked = set()
        self.revision = 0
        self.editor = None

    def submit(self, editor, key="K", allowed=True, acquired=True, composing=False,
               thread="a7", now=1):
        frozen = Binding(key, editor.choice, editor.scene.text, editor.scene.refs,
                         thread=thread)
        if self.original:
            return self.state if frozen == self.original else "conflict"
        if composing or not allowed or not editor.ready(now):
            return "blocked"
        self.original = frozen
        self.editor = editor
        self.writer = True
        self.calls.append(("acquire", frozen))
        if not acquired:
            self.state = "not-sent"
            self.writer = False
        else:
            self.calls.append(("start", frozen))
            self.calls.append(("send", frozen))
            self.state = "unknown"
        return self.state

    def resend(self):
        # A correct core never resends an unknown attempt; the fault does.
        if self.original and self.state == "unknown" and "auto-resend" in self.faults:
            self.calls.append(("send", self.original))

    def receipt(self, binding, revision, evidence):
        # Lifecycle: unknown -> accepted -> terminal. ack only applies while
        # unknown and keeps the writer; a matching terminal applies from
        # either live state and releases it. A "not_sent" claim after any
        # dispatch evidence is contradictory and stays isolated.
        foreign_ok = "foreign-receipt" in self.faults
        if not self.original or not evidence or self.state not in ("unknown", "accepted"):
            return False
        if binding != self.original and not foreign_ok:
            return False
        if revision <= self.revision:
            return False
        if evidence == "ack":
            if self.state != "unknown":
                return False
            self.state = "accepted"
        elif evidence in ("succeeded", "failed", "interrupted"):
            # A verified terminal releases the logical writer on this thread.
            self.state = evidence
            self.writer = False
        else:
            return False
        self.revision = revision
        if "receipt-clears-draft" in self.faults and self.editor is not None:
            self.editor.scene = Scene()
        return True

    def lookup(self, operation, proof=None, scope_live=True):
        if operation in self.checked or self.state == "unknown" and not self.original:
            return self.state
        if self.state == "accepted":
            # Acceptance is no longer queried. Only a terminal reconcile is
            # still meaningful, and it costs one registered query.
            if proof is None or proof.evidence not in ("succeeded", "failed", "interrupted"):
                return self.state
        elif self.state != "unknown":
            return self.state
        if not scope_live and "revoked-query" not in self.faults:
            return self.state
        self.checked.add(operation)
        self.calls.append(("query", self.original))
        if proof is not None:
            self.receipt(proof.binding, proof.revision, proof.evidence)
        return self.state

    def count(self, kind):
        return sum(action == kind for action, _ in self.calls)


class World:
    """One profile: two chats, draft archive, sessions, grants and clock."""
    def __init__(self, faults=()):
        self.faults = frozenset(faults)
        self.editors = {"W": Composer("W", faults=faults),
                        "X": Composer("X", faults=faults)}
        self.archive = Archive()
        self.sessions = {"S1": ("W", "A", Choice().key("a7"))}
        self.now, self.read_expiry = 1, 5
        self.read_enabled = True
        self.online = True
        self.generation = 3
        # Grants bind harness, model and connection generation: they never
        # transfer across environments, models or reconnects.
        self.grants = {name: {"state": "fresh", "harness": "A", "model": "m7",
                              "generation": self.generation}
                       for name in ("G1", "G2")}
        # Profile-wide request ledger: one requestId registers at most one
        # attempt. Same id with same frozen inputs reads the old result.
        self.requests = {}
        # Logical writer per native thread key (source, account, profile,
        # thread). Held while the attempt is unresolved; released by a
        # verified terminal or by proven zero-send.
        self.writers = {}

    def editor(self, chat="W"):
        return self.editors[chat]

    def open_draft(self, chat="W"):
        # First open allocates a stable draftId, idempotently (fixture-local
        # rule; the candidate contract has no CreateDraft action).
        return self.archive.allocate(chat)

    def reopen(self):
        # New window generation restores recorded facts only; nothing resends.
        self.generation += 1
        for editor in self.editors.values():
            editor.choice = replace(editor.choice, generation=self.generation)

    def reconnect(self):
        self.online = True

    def spend(self, grant):
        if self.grants.get(grant, {}).get("state") != "fresh":
            return False
        self.grants[grant]["state"] = "spent"
        return True

    def owns(self, sid, editor):
        if sid not in self.sessions:
            return False
        owner, harness, key = self.sessions[sid]
        choice = editor.choice
        return (owner, harness, key) == (choice.chat, choice.harness, choice.key(key[-1]))

    def read_scope_live(self):
        return self.read_enabled and self.now < self.read_expiry

    def submit(self, trace, editor, key="K", grant="G1", allowed=True,
               acquired=True, composing=False, thread="a7"):
        # Replay of a recorded request reads the old result, even after the
        # grant is spent. A first registration spends the grant only when the
        # attempt actually enters the ledger.
        if trace.original is not None:
            return trace.submit(editor, key)
        frozen = Binding(key, editor.choice, editor.scene.text, editor.scene.refs,
                         thread=thread)
        entry = self.requests.get(key)
        if entry is not None:
            old_frozen, old_trace = entry
            return old_trace.state if old_frozen == frozen else "conflict"
        permit = self.grants.get(grant)
        if permit is None:
            return "denied"
        choice = editor.choice
        if (permit["harness"], permit["model"], permit["generation"]) != (
                choice.harness, choice.model, self.generation):
            return "denied"
        if permit["state"] != "fresh":
            return "spent"
        if composing or not allowed or not self.online or not editor.ready(self.now):
            return "blocked"
        holder = self.writers.get(choice.key(thread))
        if holder is not None and holder.writer:
            # Unresolved attempt on this thread: no redispatch, no spend.
            return "busy"
        self.spend(grant)
        result = trace.submit(editor, key, True, acquired, composing, thread=thread,
                              now=self.now)
        if trace.original is not None:
            self.requests[key] = (trace.original, trace)
            if trace.writer:
                self.writers[choice.key(thread)] = trace
        return result
