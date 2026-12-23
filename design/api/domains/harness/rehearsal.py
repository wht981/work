"""Small deterministic exercise for #42. No I/O. Booleans stand for verified peer facts."""
from collections import Counter
from dataclasses import dataclass, replace
from typing import Optional


def selected_route(chat, target, routes):
    """Resolve C's opaque choice against D's local, visible routes. Never match labels."""
    route = routes.get(target.get("routeId"))
    if not (chat.get("id") and target.get("id") and target["id"] == chat.get("targetId")
            and route and route.get("id") == target.get("routeId")
            and chat["id"] == target.get("chatId") == route.get("chatId")):
        return None
    return route


@dataclass(frozen=True)
class Scope:
    chat: str = "W"
    harness: str = "A"
    source: str = "vendorA"
    account: str = "account1"
    profile: str = "profile1"
    host: str = "host1"
    directory: str = "dir1"
    checkout: str = "tree1"
    version: str = "C"
    target: int = 1
    policy: int = 1
    client: str = "client1"
    protocol: str = "v1"
    options: str = "medium"
    instance: int = 1
    connection: int = 1
    selection: int = 1

    def key(self, thread):
        return self.source, self.account, self.profile, thread


@dataclass(frozen=True)
class Catalog:
    scope: Scope
    models: tuple = ("m7",)
    actions: tuple = ("inspect", "subscribe", "resume", "new", "fork", "send")
    complete: bool = True
    expires: int = 5
    revision: int = 1


@dataclass(frozen=True)
class Intent:
    scope: Scope
    request: str = "r1"
    mode: str = "resume"
    session: Optional[str] = "S1"
    model: str = "m7"
    capability: int = 1
    source: Optional[str] = None
    cutoff: Optional[int] = None
    parts: tuple = ()


@dataclass(frozen=True)
class Observation:
    request: str
    scope: Scope
    thread: str


@dataclass
class Attempt:
    intent: Intent
    writer: tuple
    grant: str
    result: str = "unknown"


class Desk:
    ORIGINAL = ("half draft", 7, 2, "composer")

    def __init__(self):
        self.current = Scope()
        self.catalog = Catalog(self.current)
        self.now, self.read_expiry = 0, 5
        self.read_enabled = self.online = self.can_check = self.bounded = self.compatible = self.idle = True
        self.default, self.draft = "S1", self.ORIGINAL
        self.calls = Counter()
        self.sessions = {"S1": ("W", "A", self.current.key("a7"))}
        self.attempts, self.writers = {}, {}
        self.spent, self.queries = set(), set()
        self.events, self.payloads = [], []
        self.subscription = None

    def read(self, chat):
        return [sid for sid, (owner, _, _) in self.sessions.items() if owner == chat]

    def select(self, candidate):
        self.current = replace(candidate, selection=self.current.selection + 1)
        self.catalog = self.subscription = None

    def refresh(self, response=None, permitted=True, **facts):
        if not (self.online and permitted and self.compatible and self.bounded):
            return False
        self.calls["refresh"] += 1
        if response is not None and response != self.current:
            return False
        incoming = Catalog(self.current, **facts)
        if self.catalog and incoming.revision < self.catalog.revision:
            return False
        self.catalog = incoming
        return True

    def supports(self, action):
        c = self.catalog
        return bool(self.compatible and self.online and self.bounded and c and
                    c.complete and c.scope == self.current and self.now < c.expires and
                    action in c.actions)

    def owns(self, sid):
        if sid not in self.sessions:
            return False
        owner, harness, key = self.sessions[sid]
        s = self.current
        return (owner, harness, key) == (s.chat, s.harness, s.key(key[-1]))

    def observe(self, action, permitted=True, side_effect_free=True):
        if not (action in ("inspect", "subscribe") and self.supports(action) and
                self.owns("S1") and self.read_enabled and permitted and side_effect_free and self.now < self.read_expiry):
            return False
        self.calls[action] += 1
        if action == "subscribe":
            self.subscription = self.current
        return True

    def subscribed(self):
        return (self.read_enabled and self.subscription == self.current and self.supports("subscribe")
                and self.now < self.read_expiry and self.owns("S1"))

    def eligible(self, i, source_read, exact, independent):
        if not (self.current == i.scope and self.supports(i.mode) and
                self.supports("send") and i.capability == self.catalog.revision and
                i.model in self.catalog.models and self.idle):
            return False
        if i.mode == "resume":
            return self.owns(i.session) and i.source is None and i.cutoff is None
        if i.session is not None or not independent:
            return False
        if i.mode == "new":
            return i.source is None and i.cutoff is None
        if i.mode != "fork" or i.source not in self.sessions:
            return False
        chat, harness, key = self.sessions[i.source]
        # Fixture: C confirmed a new child chat. Only the first message is shareable.
        return (source_read and exact and chat == "W" and i.scope.chat == "child" and
                harness == i.scope.harness and key == i.scope.key(key[-1]) and
                i.cutoff == 1 and i.parts == ("question",))

    def submit(self, i, *, approved=True, grant="g1", acquired=True, native="a7",
               disclose=True, source_read=True, exact=True, independent=True,
               finished=False, still_valid=True):
        # A single authorized local reader. Dispatch and outcome stand in for 09/10.
        old = self.attempts.get(i.request)
        if old:
            return old.result if old.intent == i and old.grant == grant else "conflict"
        if not approved or (i.parts and not disclose) or not self.eligible(i, source_read, exact, independent):
            return "blocked"
        if i.session:
            writer = self.sessions[i.session][2]
        else:
            # One outstanding creation per logical step, even under a different request.
            writer = ("create", i.scope.chat, i.scope.harness, i.mode, i.source, i.cutoff)
        if writer in self.writers:
            return "busy"
        if grant in self.spent:
            return "spent"
        self.spent.add(grant)
        a = self.attempts[i.request] = Attempt(i, writer, grant)
        self.writers[writer] = i.request
        self.calls["acquire"] += 1
        if not acquired or not still_valid:
            a.result = "not-sent"  # Positive zero-send evidence in this fixture.
            del self.writers[writer]
            return a.result
        self.calls["send"] += 1
        self.payloads.append(i.parts)
        if native is not None:
            self.accept(a, Observation(i.request, i.scope, native))
        if finished and a.result == "accepted":
            del self.writers[a.writer]
            a.result = "reply"
        return a.result

    def accept(self, a, obs):
        i = a.intent
        if (a.result != "unknown" or obs.request != i.request or
                obs.scope != i.scope or not obs.thread):
            return
        key = i.scope.key(obs.thread)
        if i.session:
            if key != a.writer:
                return
        else:
            if key in self.writers or any(existing == key for _, _, existing in self.sessions.values()):
                a.result = "conflict"
                return
            sid = "S" + str(len(self.sessions) + 1)
            self.sessions[sid] = (i.scope.chat, i.scope.harness, key)
            self.writers[key] = self.writers.pop(a.writer)
            a.writer = key
            self.events.append(("SessionBound", sid, i.scope.chat, i.request))
        a.result = "accepted"

    def check(self, query, request, obs):
        a = self.attempts[request]
        # Lookup permission is scoped to the original route, independent of screen focus.
        if (a.result == "unknown" and self.can_check and self.now < self.read_expiry
                and query not in self.queries):
            self.queries.add(query)
            self.calls["lookup"] += 1
            self.accept(a, obs)
        return a.result


@dataclass
class ReturnChannel:
    desk: Desk
    original: Scope
    call: str
    outcome: Optional[str] = None

    def give(self, call, scope, *, waiting=True, disclose=True, supported=True, lost=False):
        if not (call == self.call and scope == self.original and waiting and disclose and supported):
            return "report-only"
        if not self.outcome:
            self.desk.calls["return"] += 1
            self.outcome = "unknown" if lost else "delivered"
        return self.outcome
