"""Isolated workspace, scheduling and review fixtures. No Git mutation or agent call."""
from dataclasses import dataclass, replace
from pathlib import Path
from tempfile import TemporaryDirectory


@dataclass(frozen=True)
class Checkout:
    head: str
    content: str = "tree"
    branch: str = "topic"
    same_root: bool = True
    empty: bool = True
    directory_id: str = "slot"
    parent: str = "approved"


def workspace():
    with TemporaryDirectory(prefix="d2-workspace-") as root:
        base = Path(root)
        original = Checkout("A")
        current = Checkout("B")
        rebound = replace(current, parent="other")
        target = base / current.parent / "only.txt"
        decoy = base / rebound.parent / target.name
        target.parent.mkdir()
        decoy.parent.mkdir()
        approvals = {original}
        attempts = {}

        def submit(request, frozen, observed):
            if request in attempts:
                return "unknown"
            if (observed != frozen or frozen not in approvals or not observed.same_root
                    or not observed.empty):
                return None
            attempts[request] = frozen
            with (base / observed.parent / target.name).open("x", encoding="utf-8") as handle:
                handle.write(observed.head)
            return "unknown"

        def inspect(request, observed):
            # A read after interruption can only attest the originally approved location.
            frozen = attempts[request]
            if (not observed.same_root or observed.directory_id != frozen.directory_id
                    or observed.parent != frozen.parent):
                return None
            obj = base / observed.parent / target.name
            return obj.name + "@" + obj.read_text(encoding="utf-8")

        for drift in (None, current, replace(original, branch="other"),
                      replace(original, content="other"), replace(original, empty=False),
                      replace(original, same_root=False)):
            submit("old", original, drift)
        submit("new", current, current)
        stale = len(attempts)
        approvals.add(current)
        submit("moved", current, rebound)
        rebound_creates = len(attempts) - stale
        submit("new", current, current)
        submit("new", current, current)
        others = set(base.rglob("*")) - {target.parent, decoy.parent, target}

        # Same slot number, filename and bytes. Only the parent differs.
        with decoy.open("x", encoding="utf-8") as handle:
            handle.write(current.head)
        moved = inspect("new", replace(rebound, empty=False))
        original_object = inspect("new", replace(current, empty=False))
        return {"workspace.stale_writes": stale, "workspace.creates": len(attempts),
                "workspace.other": len(others), "workspace.rebound_creates": rebound_creates,
                "reopen.rebound_matches": int(moved is not None),
                "reopen.object": original_object}


@dataclass(frozen=True)
class ReviewStep:
    source: str
    target: str
    version: str


def review_eligible(intent, selected, frozen, current, *, capability=True, readable=True):
    # Eligibility only. No proposal or selection receipt confers a send permit.
    return (intent == "request_review" and selected and capability and readable
            and bool(frozen) and frozen == current)


def schedule():
    graph = {"A": set(), "B": {"A"}, "C": {"A"}, "D": {"B", "C"}, "E": set()}
    done, occupied, started = {"A"}, {}, []

    def ready(task):
        return graph[task] <= done and task not in done and task not in occupied

    steps = (ReviewStep("a", "B", "1"), ReviewStep("b", "C", "1"))
    eligible = review_eligible("request_review", True, steps, steps)
    read_actions = sum(review_eligible(intent, True, steps, steps)
                       for intent in ("lookup", "compare"))

    def claim(task, agent, confirmed):
        if (eligible and confirmed and ready(task) and agent not in occupied.values()
                and len(occupied) < 2):
            occupied[task] = agent
            started.append(task)

    claim("B", 1, False)
    unconfirmed = len(started)
    for task, agent in (("B", 1), ("C", 1), ("B", 2), ("C", 2), ("E", 3)):
        claim(task, agent, True)
    peak = len(occupied)
    unknown = {"B"}
    done.add("C")
    del occupied["C"]
    claim("D", 3, True)
    blocked = int(ready("D") or "D" in occupied)
    claim("E", 3, True)
    independent = int(occupied.get("E") == 3)
    # Same graph revision, new acceptance facts. A late old owner cannot release B.
    if occupied["B"] == 2:
        del occupied["B"]
    retained = int(occupied.get("B") == 1)
    del occupied["B"]
    done.add("B")
    was_ready = ready("D")
    done.remove("B")
    return {"proposal.read_actions": read_actions, "scheduler.unconfirmed": unconfirmed, "scheduler.peak": peak,
            "scheduler.duplicate": len(started) - len(set(started)),
            "scheduler.D_ready": blocked, "scheduler.B": "unknown" if "B" in unknown else "done",
            "scheduler.C": "done" if "C" in done else "pending",
            "scheduler.E": independent, "scheduler.retained": retained,
            "scheduler.revoked": int(was_ready and not ready("D") and "D" not in started)}


def review():
    history = [(frozenset("AB"), "C", "human")]
    tasks, old, _ = history[0]

    def accepted(group, version):
        return sum(t == group and v == version and reviewer == "human" for t, v, reviewer in history)

    reused = accepted(frozenset("BC"), old)
    before, after = {"A": 1, "B": 1}, {"A": 1, "B": 2}
    retested = sorted(task for task in after if before.get(task) != after[task])
    current = "D"
    # Before any superseding delivery exists, the old decision becomes historical.
    current_acceptances = accepted(tasks, current)
    author = "writer"
    for reviewer, version in ((author, current), ("peer", old), ("peer", current)):
        if reviewer != author and version == current:
            history.append((tasks, version, reviewer))
    return {"review.cross_set": reused, "review.self": sum(r == author for _, _, r in history),
            "review.human": sum(v == current and r == "human" for _, v, r in history),
            "review.window": current_acceptances, "review.retested": "".join(retested),
            "review.history": accepted(frozenset("BA"), old),
            "review.independent": history.count((tasks, current, "peer"))}


def tool_return():
    first, second = ReviewStep("a", "B", "1"), ReviewStep("b", "C", "D")
    steps = (first, second)
    invalid = sum(review_eligible("request_review", True, steps, changed)
                  for changed in ((second, first), (first, replace(second, source="a")),
                                  (first, replace(second, target="other")),
                                  (first, replace(second, version="E"))))
    invalid += sum(review_eligible("request_review", True, steps, steps, **revocation)
                   for revocation in ({"capability": False}, {"readable": False}))
    sent, reads, returned = [], [], set()
    for state in ("waiting", "ended"):
        binding = ("original", "call-7", "D")
        for action, version in (("read", "D"), ("return", "C"), ("return", "D"), ("return", "D")):
            if action == "read":
                reads.append(state)
                continue
            key = (binding[0], binding[1], version)
            current = (first, replace(second, version=version))
            if not review_eligible("request_review", True, steps, current):
                continue
            if state == "waiting" and key == binding and key not in returned:
                sent.append((state, key, action))
                returned.add(key)
        returned.clear()
    return {"proposal.invalid": invalid, "wire.waiting": sum(state == "waiting" for state, _, _ in sent),
            "wire.ended": sum(state == "ended" for state, _, _ in sent),
            "wire.stale": sum(key[2] != "D" for _, key, _ in sent),
            "lookup.returns": sum(action == "read" for _, _, action in sent),
            "lookup.reads": len(reads), "wire.target": sent[0][1][0]}
