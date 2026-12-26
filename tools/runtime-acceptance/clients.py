"""In-memory peers only. Source and epoch come from the receiving channel."""
import json
from collections import Counter
from dataclasses import dataclass
from typing import Union


@dataclass(frozen=True)
class Route:
    source: str
    thread: str = "thread-7"
    epoch: int = 1
    turn: Union[int, str] = 3
    item: str = "tool-1"
    approval: Union[int, str] = 7
    profile: str = "local"
    attempt: str = "original"


class Wire:
    def __init__(self):
        self.bytes = bytearray()

    def emit(self, **frame):
        self.bytes.extend(json.dumps(frame, sort_keys=True).encode() + b"\n")

    def read(self):
        return [json.loads(line) for line in self.bytes.splitlines()]


def codex():
    wire = Wire()
    for method in ("initialize", "initialized", "thread/read"):
        wire.emit(method=method)
    a = Route("codex", "A")
    b = Route("codex", "B")
    pending = {a}
    wire.emit(method="turn/interrupt", thread=b.thread, turn=b.turn)
    terminal = set()
    # Interrupt ACK is not a terminal observation.
    at_ack = len(terminal)
    for answer in (b, Route("codex", "A", turn=4), Route("codex", "A", approval="7"),
                   Route("codex", "A", profile="other"), Route("codex", "A", item="tool-2"), a, a):
        if answer in pending:
            pending.remove(answer)
            wire.emit(id=answer.approval, result="deny", thread=answer.thread)
    terminal.add(b)
    epoch = 2
    pending = {Route("codex", "A", epoch)}
    for late in (a, b):
        if late.epoch == epoch and late in pending:
            wire.emit(id=late.approval, result="deny", thread=late.thread, stale=True)
    frames = wire.read()
    methods = [f["method"] for f in frames if "method" in f]
    answers = [f for f in frames if "result" in f]
    stops = [f for f in frames if f.get("method") == "turn/interrupt"]
    return {"wire.handshake": "/".join(methods[:2]), "wire.answer_thread": answers[0]["thread"],
            "wire.answer_id": answers[0]["id"], "wire.answers": len(answers),
            "wire.interrupt": stops[0]["thread"], "wire.stops": len(stops),
            "wire.stale": sum("stale" in f for f in frames), "wire.read": methods.count("thread/read"),
            "wire.resume": methods.count("thread/resume"), "wire.resends": methods.count("turn/start"),
            "wire.other": sum(m not in {"initialize", "initialized", "thread/read", "turn/interrupt"}
                              for m in methods),
            "ack.terminal": at_ack, "session.B": "interrupted" if terminal == {b} else "unknown"}


def kimi():
    a, b = Route("kimi", "A"), Route("kimi", "B")
    chunks, ended, tools = Counter(), set(), set()
    wire = Wire()
    # A and B use the same request number on distinct sessions. The number
    # alone cannot end B, even if it arrives last.
    events = [(b, "chunk"), (a, "chunk"), (a, "tool"), (a, "tool"),
              (Route("kimi", "B", 0), "end"), (a, "end"), (a, "end"),
              (Route("opencode", "B"), "end"), (b, "sample"), (b, "end"), (b, "end")]
    first = set()
    for route, kind in events:
        if route not in {a, b} or route in ended:
            continue
        if kind == "sample":
            first = set(ended)
        elif kind == "chunk":
            chunks[route] += 1
        elif kind == "tool" and route not in tools:
            tools.add(route)
            wire.emit(id=route.approval, option="deny", thread=route.thread)
        elif kind == "end":
            ended.add(route)
    frames = wire.read()
    denials = frames.count({"id": 7, "option": "deny", "thread": "A"})
    return {"kimi.A.end": int(a in first), "kimi.B.end": int(b in first), "kimi.final": len(ended),
            "kimi.A.chunks": chunks[a], "kimi.B.chunks": chunks[b],
            "wire.denials": denials, "wire.other": len(frames) - denials,
            "wire.resends": sum(f.get("method") == "session/prompt" for f in frames)}


@dataclass
class Clock:
    seconds: int = 0

    def advance(self, step):
        self.seconds += step


def opencode(budget=30):
    clock, wire = Clock(), Wire()
    route = Route("opencode")
    for rid, method in enumerate(("initialize", "session/new"), start=1):
        wire.emit(method=method, id=rid)
    wire.emit(method="session/prompt", id=route.turn)
    stage, state = "await_first_frame", "pending"
    deadline = clock.seconds + budget
    snapshots = []
    for delta in (29, 56):
        clock.advance(delta)
        if clock.seconds >= deadline and state == "pending":
            state = "unknown"
        snapshots.append(state)
    applied = []
    for reply, kind in ((Route("kimi"), "end"), (Route("opencode", epoch=0), "end"),
                        (Route("opencode", turn=2), "end"), (Route("opencode", turn="3"), "end"),
                        (Route("opencode", attempt="other"), "end"),
                        (Route("opencode", profile="other"), "end"), (route, "late_text")):
        if reply == route and kind == "end":
            applied.append(reply)
            state = "succeeded"
    sends = sum(f["method"] == "session/prompt" for f in wire.read())
    return {"wire.sends": sends, "wire.resends": max(0, sends - 1),
            "clock.seconds": clock.seconds, "clock.before": snapshots[0], "clock.budget": budget,
            "session.last": "Submitted" if sends == 1 else "unproven",
            "session.stage": stage, "session.state": state, "session.foreign_receipts": len(applied)}


def timeouts():
    short = opencode()
    return {**short, "clock.long_budget": opencode(90)["session.state"]}


def handoff():
    routes = [Route(source) for source in ("codex", "kimi", "opencode")]
    inbox = {route: route.source for route in routes}
    owners = {f"{route.source}.owner": inbox.get(route) for route in reversed(routes)}
    foreign, answers, stale = [], [], []

    def answer(ticket, channel):
        if ticket in inbox and ticket == channel:
            answers.append((ticket.source, channel.source))

    for original in routes:
        for received_on in routes:
            answer(original, received_on)
            if received_on == original:
                continue
            if inbox.get(received_on) == original.source:
                foreign.append(received_on)
        old = Route(original.source, epoch=0)
        if old in inbox:
            stale.append(old)
    # Select two, disclose one, then revoke that one before reusing the manifest.
    selected, allowed = {"note", "other"}, {"note"}
    manifest = selected & allowed
    initially = len(manifest)
    allowed.clear()
    wire = Wire()
    if manifest <= allowed:
        for item in manifest:
            wire.emit(method="disclose", item=item)
    frames = wire.read()
    ids = {(r.thread, r.turn, r.item, r.approval) for r in routes}
    return {**owners, "route.misattributed": len(foreign), "wire.cross_answers": sum(a != b for a, b in answers),
            "route.own_answers": sum(a == b for a, b in answers),
            "wire.disclosures": sum(f["method"] == "disclose" for f in frames),
            "wire.new": sum(f["method"] == "send" for f in frames), "route.stale": len(stale),
            "route.same_ids": len(inbox) if len(ids) == 1 else 0, "manifest.before": initially}
