"""Finite, serialized examples for #43. Synthetic ports only, no production types."""
from copy import deepcopy
from dataclasses import dataclass
from typing import Optional


@dataclass(frozen=True)
class Scope:
    actor: str = "user"
    account: str = "fixture"
    session: str = "S1"
    version: str = "C"
    message_rev: int = 1
    content: str = "半句"
    budget: int = 1
    step: str = "edit"
    parent: Optional[str] = None
    dependency: Optional[str] = None


@dataclass(frozen=True)
class Proof:
    run: str = "T1"
    account: str = "fixture"
    session: str = "S1"
    version: str = "C"
    event: str = "e1"
    phase: str = "accepted"
    evidence: str = "ack"


@dataclass
class Attempt:
    scope: Scope
    state: str = "unknown"
    revision: int = 1


class Core:
    def __init__(self):
        self.editor = ("W", "半句", 2, 0)
        self.directory = "ready"
        self.known_api = self.constrained = self.read = self.read_only_path = True
        self.can_stop = self.can_approve = self.can_disclose = True
        self.revoked = False
        self.version = "C"
        self.now, self.deadline = 10, 20
        self.connection = 1
        self.grants, self.spent = {}, set()
        self.submissions, self.runs, self.writers, self.events = {}, {}, {}, {}
        self.queries, self.stops, self.pending, self.resolved = {}, set(), set(), set()
        self.waiting, self.returns, self.rules = {}, {}, {}
        self.review_calls, self.return_targets = {}, {}
        self.return_read_path = False
        self.calls = {key: [] for key in ("acquire", "start", "send", "query", "answer", "stop", "return", "return_query")}

    def reopen(self):
        # Restore the last recorded facts, including deduplication keys, without a pump.
        copy = deepcopy(self)
        copy.calls = self.calls  # independent observer spans openings
        copy.connection += 1
        return copy

    def allow(self, permit, scope):
        self.grants.setdefault(permit, scope)

    def live(self):
        return self.known_api and not self.revoked and self.now < self.deadline

    def submit(self, key, scope, permit, outcome="ack"):
        return self._register(key, scope, permit, outcome, analysis_call=None)

    def _register(self, key, scope, permit, outcome, analysis_call):
        if key in self.queries:
            return "conflict"
        if key in self.submissions:
            old, bound, run = self.submissions[key]
            return run if (old, bound) == (scope, permit) else "conflict"
        if self.directory != "ready":
            return self.directory
        if not self.live() or not self.constrained or not self.can_disclose or self.grants.get(permit) != scope:
            return "denied"
        if scope.version != self.version:
            return "stale"
        if permit in self.spent:
            return "spent"
        if scope.parent and scope.parent not in self.runs:
            return "invalid_source"
        if scope.step == "analyze" and analysis_call is None:
            return "blocked"
        if scope.dependency:
            call = self.review_calls.get(scope.dependency)
            if call and (analysis_call != call or call in self.returns):
                return "blocked"
            source = self.runs.get(scope.dependency)
            if not source or source.state != "succeeded" or source.scope.version != scope.version:
                return "waiting"
        # In these fixtures step denotes one stable logical action, independent of routing.
        writer = (scope.account, scope.session)
        if writer in self.writers or any(self.runs[r].scope.step == scope.step for r in self.writers.values()):
            return "busy"

        run = "T" + str(len(self.runs) + 1)
        self.spent.add(permit)
        self.writers[writer] = run
        self.submissions[key] = (scope, permit, run)
        self.runs[run] = Attempt(scope)
        if outcome == "registered":
            return run
        self.calls["acquire"].append(run)
        if outcome == "before_recording_refusal":
            return run
        if outcome == "revoked_during_acquire":
            self.revoked = True
        if outcome == "refused" or not self.live():
            self.runs[run] = Attempt(scope, "not_sent", 2)
            del self.writers[writer]
            return run
        self.calls["start"].append(run)
        self.calls["send"].append(scope)
        if outcome == "ack":
            self.observe(Proof(run, scope.account, scope.session, scope.version, "ack-" + run))
        return run

    def observe(self, proof):
        attempt = self.runs.get(proof.run)
        key = (proof.account, proof.session, proof.event)
        if not attempt or key in self.events or not proof.evidence.strip() or not proof.event:
            return False
        s = attempt.scope
        if (proof.account, proof.session, proof.version) != (s.account, s.session, s.version):
            return False
        terminal = {"succeeded", "failed", "interrupted"}
        if attempt.state not in ("unknown", "accepted") or proof.phase not in terminal | {"accepted"}:
            return False
        if attempt.state == proof.phase:
            return False
        self.events[key] = proof
        attempt.state = proof.phase
        attempt.revision += 1
        if proof.phase in terminal:
            self.release_if_idle(proof.run)
        return True

    def release_if_idle(self, run):
        attempt = self.runs[run]
        if attempt.state not in ("succeeded", "failed", "interrupted"):
            return
        if any(route[0] == run for route, _ in self.pending):
            return
        writer = (attempt.scope.account, attempt.scope.session)
        if self.writers.get(writer) == run:
            del self.writers[writer]

    def lookup(self, key, run, proof, crash=False, expected=1):
        a = self.runs[run]
        if key in self.submissions:
            return "conflict"
        if key in self.queries:
            return a.state if self.queries[key] == (run, expected) else "conflict"
        if a.state == "unknown" and a.revision == expected and self.live() and self.read and self.read_only_path:
            self.queries[key] = (run, expected)
            if not crash:
                self.calls["query"].append(a.scope)
                if proof.run == run:
                    self.observe(proof)
        return a.state

    def route(self, run):
        return (run, self.connection, self.runs[run].scope.session, "turn-" + run)

    def current(self, route):
        run = route[0]
        return (self.live() and run in self.runs and self.route(run) == route
                and self.runs[run].state == "accepted")

    def stop(self, run, route):
        if not self.can_stop or route[0] != run or not self.current(route) or run in self.stops:
            return False
        self.stops.add(run)
        self.calls["stop"].append(route)
        return True

    def ask(self, route, item):
        key = (route, item)
        if not self.current(route) or key in self.pending or key in self.resolved:
            return False
        self.pending.add(key)
        return True

    def resolve(self, route, item):
        self.pending.discard((route, item))
        self.resolved.add((route, item))
        self.release_if_idle(route[0])

    def answer(self, route, item):
        if not self.can_approve or not self.current(route) or (route, item) not in self.pending:
            return False
        self.resolve(route, item)
        self.calls["answer"].append((route, item))
        return True

    def link_review(self, call, route, review):
        if not self.current(route) or self.runs[review].scope.parent != route[0]:
            return False
        if review in self.review_calls or call in self.waiting:
            return False
        self.waiting[call] = route
        self.review_calls[review] = call
        return True

    def return_report(self, call, review, version, disclosed, lost=False):
        route = self.waiting.get(call)
        if not self.can_disclose or not disclosed or call in self.returns:
            return False
        source = self.runs.get(review)
        if not source or self.review_calls.get(review) != call or not route or not self.current(route):
            return False
        if (source.scope.parent != route[0] or source.state != "succeeded"
                or source.scope.version != version or version != self.version):
            return False
        self.returns[call] = "unknown"
        target = (route, call, review, version)
        self.return_targets["return-" + call] = target
        self.calls["return"].append(target)
        if not lost:
            self.returns[call] = "received"
        return True

    def lookup_return(self, key, return_id, proof=None, expected=1):
        # One fixed delivery per review in this fixture. A Run receipt cannot stand in for this tuple.
        target = self.return_targets.get(return_id)
        if not target:
            return "missing"
        call = target[1]
        request = ("return", return_id, expected)
        if key in self.submissions or (key in self.queries and self.queries[key] != request):
            return "conflict"
        if (self.returns[call] == "unknown" and expected == 1 and key not in self.queries
                and self.live() and self.read and self.return_read_path):
            self.queries[key] = request
            self.calls["return_query"].append(target)
            if proof == target:
                self.returns[call] = "received"
        return self.returns[call]

    def analyze(self, trigger, call, scope, permit, disclosed=True):
        # All triggers in this example refer to the same verified report and original call.
        if call in self.returns or not disclosed or not scope.dependency:
            return "blocked"
        if self.review_calls.get(scope.dependency) != call or scope.parent:
            return "invalid_source"
        origin = self.runs[self.waiting[call][0]]
        if origin.state != "succeeded" or scope.session != origin.scope.session:
            return "blocked"
        if trigger in self.rules:
            prior, run = self.rules[trigger]
            return run if prior == scope else "conflict"
        run = self._register("rule-" + trigger, scope, permit, "ack", call)
        if run in self.runs:
            self.rules[trigger] = (scope, run)
        return run
