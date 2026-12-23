"""Synthetic chat observations only. No transport, persistence or peer code."""
import argparse
from dataclasses import dataclass, replace
from itertools import permutations
import json
import math
import os
from pathlib import Path
import re
import subprocess
import unittest

HERE = Path(__file__).resolve().parent
PILOT = "9ab0a44ac8db72c582817d863c88cae1ae0a1e90"
BASE = "9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0"


def expectations():
    # Read the human-facing oracle independently of the simulation.
    rows = {}
    for line in (HERE / "README.md").read_text(encoding="utf-8").splitlines():
        if line.startswith("| chat."):
            name, fixture, sends, reads, result, visible = map(str.strip, line.strip("|").split("|"))
            if name in rows or not visible:
                raise ValueError(name)
            rows[name] = (fixture, int(sends), int(reads), result)
    return rows


def git_text(commit, path):
    return subprocess.check_output(
        ["git", "--no-pager", "show", f"{commit}:{path}"], cwd=HERE, encoding="utf-8",
        env=dict(os.environ, GIT_NO_LAZY_FETCH="1", GIT_ALLOW_PROTOCOL=""),
    )


def compare_sources():
    js = git_text(PILOT, "engineering/p0/D/collab/chat.js")
    matches = re.findall(
        r"\{id:'(chat\.[\w-]+)'[^{}]*fixture:'([\w-]+)'[^{}]*"
        r"expect:\{sends:(\d+),reads:(\d+),result:'([\w-]+)'\}", js)
    pilot = {name: (fixture, int(s), int(r), result) for name, fixture, s, r, result in matches}
    table = git_text(BASE, "design/api/v0.1/SCENARIOS.md")
    rows = [list(map(str.strip, line.strip("|").split("|")))
            for line in table.splitlines() if line.startswith("| chat.")]
    overall = {row[0]: (int(row[6]), int(row[7]), row[8]) for row in rows if len(row) == 12}
    if not (len(matches) == len(rows) == len(pilot) == 10 and pilot == expectations()
            and overall == {name: values[1:] for name, values in pilot.items()}):
        raise ValueError("核对 #9、#38 与本域的情景、替身、次数及结果")
    print("#9 × #38 × #41  十行一致", flush=True)


@dataclass(frozen=True)
class Scene:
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
        return math.isfinite(self.scroll) and self.scroll >= 0 and self.area in ("draft", "material")


class Archive:
    """One saved draft per chat. Checkpoint history is immutable."""
    def __init__(self):
        self.history = {}
        self.writes = {}

    def save(self, key, chat, expected, scene, allowed=True):
        if not allowed:
            return "denied"
        args = chat, expected, scene
        if key in self.writes:
            return expected + 1 if self.writes[key] == args else "conflict"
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
    chat: str = "W"
    selection: int = 1
    harness: str = "A"
    scope: str = "profile-1:C"
    generation: int = 3
    model: str = "m7"


class Composer:
    def __init__(self, chat="W", chat_capability=True):
        self.chat_capability = chat_capability
        self.scene = Scene()
        self.choice = Choice(chat=chat)
        self.catalog = None

    def switch(self, harness, model):
        self.choice = replace(self.choice, selection=self.choice.selection + 1,
                              harness=harness, model=model)
        self.catalog = None
        return self.choice

    def receive(self, choice, models, now=1, expiry=5, complete=True):
        if choice != self.choice:
            return False
        if not self.chat_capability or now >= expiry or not complete:
            self.catalog = None
            return False
        self.catalog = (models, expiry)
        return True

    def ready(self, now=1):
        return bool(self.catalog and now < self.catalog[1] and self.choice.model in self.catalog[0])


@dataclass(frozen=True)
class Binding:
    request: str
    target: Choice
    text: str
    refs: tuple
    message: str = "M1"
    message_revision: int = 1
    run: str = "T1"
    version: str = "B"


class Trace:
    """Observe one synthetic submission. The original binding survives UI changes."""
    def __init__(self):
        self.calls = []
        self.original = None
        self.state = "blocked"
        self.writer = False
        self.checked = set()
        self.revision = 0

    def submit(self, editor, key="K", allowed=True, acquired=True, composing=False):
        frozen = Binding(key, editor.choice, editor.scene.text, editor.scene.refs)
        if self.original:
            return self.state if frozen == self.original else "conflict"
        if composing or not allowed or not editor.ready():
            return "blocked"
        self.original = frozen
        self.writer = True
        self.calls.append(("acquire", frozen))
        if not acquired:
            self.state = "not-sent"
            self.writer = False
        else:
            self.calls.append(("send", frozen))
            self.state = "unknown"
        return self.state

    def receipt(self, binding, revision, proof):
        if (not self.original or binding != self.original or not proof
                or revision <= self.revision or self.state != "unknown"):
            return False
        self.state = "accepted"
        self.revision = revision
        return True

    def lookup(self, operation, proof=None, allowed=True, now=1, expiry=5):
        if self.state != "unknown" or not allowed or now >= expiry or operation in self.checked:
            return
        self.checked.add(operation)
        self.calls.append(("lookup", self.original))
        self.receipt(self.original, self.revision + 1, proof)

    def count(self, kind):
        return sum(action == kind for action, _ in self.calls)


class ChatExamples(unittest.TestCase):
    def test_ten(self):
        cases = expectations()
        self.assertEqual(len(cases), 10)
        for name, (fixture, sends, reads, outcome) in cases.items():
            with self.subTest(name=name):
                ui, trace = Composer(), Trace()
                if fixture not in ("loading", "offline"):
                    ui.receive(ui.choice, () if fixture == "empty" else ("m7",))
                trace.submit(ui, allowed=fixture != "denied", acquired=fixture != "not-sent")
                if fixture == "offline":
                    ui.receive(ui.choice, ("m7",))  # reconnect has no submit
                if fixture in ("accepted", "reply"):
                    self.assertTrue(trace.receipt(trace.original, 1, "ack"))
                if fixture == "lost":
                    tabs = {"W": ui, "X": Composer("X")}
                    ui = tabs["X"]
                    ui.scene = Scene("另一段文字")
                    ui = tabs["W"]
                    self.assertEqual(ui.scene, Scene())
                    ui.scene = Scene("回来改新稿")
                    trace.lookup("first")
                    self.assertEqual(trace.state, "unknown")
                    trace.lookup("first")  # duplicate click
                    trace.lookup("second", "ack")
                    self.assertEqual(tabs["X"].scene, Scene("另一段文字"))
                if fixture in ("revoked", "expired", "accepted"):
                    trace.lookup("after", "invalid", allowed=fixture != "revoked",
                                 now=5 if fixture == "expired" else 1)
                result = trace.state
                if fixture == "reply" and result == "accepted":
                    result = "reply"  # independent synthetic reply for display only
                self.assertEqual((trace.count("send"), trace.count("lookup"), result),
                                 (sends, reads, outcome))
                self.assertEqual(trace.count("acquire"), int(sends > 0 or fixture == "not-sent"))
                self.assertEqual(trace.writer, sends > 0)
                self.assertEqual(ui.scene, Scene("回来改新稿") if fixture == "lost" else Scene())
                self.assertTrue(all(binding == trace.original for _, binding in trace.calls))
                print(name, result, sends, reads)

    def test_same_chat_all_orders(self):
        for order in permutations(("old-A", "old-B", "fresh-A", "receipt")):
            with self.subTest(order=order):
                ui, trace = Composer(), Trace()
                a1 = ui.choice
                ui.receive(a1, ("m7",))
                trace.submit(ui)
                original = trace.original
                trace.lookup("one")
                b = ui.switch("B", "m2")
                ui.scene = Scene("写到这里，继续", 7, 2, 63)
                a3 = ui.switch("A", "m7")
                self.assertFalse(ui.ready())
                for event in order:
                    if event == "receipt":
                        trace.lookup("two", "ack")
                    elif event == "fresh-A":
                        self.assertTrue(ui.receive(a3, ("m7",)))
                    else:
                        stale = a1 if event == "old-A" else b
                        self.assertFalse(ui.receive(stale, ("m9",)))
                    self.assertEqual(ui.choice, Choice(selection=3))
                    self.assertEqual(ui.scene, Scene("写到这里，继续", 7, 2, 63))
                self.assertTrue(ui.ready())
                self.assertEqual(trace.state, "accepted")
                self.assertEqual(trace.calls, [(op, original) for op in ("acquire", "send", "lookup", "lookup")])
                self.assertEqual(original, Binding("K", a1, Scene().text, Scene().refs))

    def test_stale_window_and_return(self):
        store = Archive()
        first = Scene()
        second = Scene("新稿还有两行", 6, 1, 70)
        self.assertEqual(store.save("k", "W", 0, first), 1)
        self.assertEqual(store.save("k", "W", 0, first), 1)
        self.assertEqual(store.save("k", "W", 0, second), "conflict")
        self.assertEqual(store.save("k", "W", 0, first, allowed=False), "denied")
        self.assertEqual(store.save("k2", "W", 1, second), 2)
        self.assertEqual(store.save("old", "W", 1, first), "stale")
        self.assertEqual(store.restore("W", 1, ("paper", "C")), ("preview", first))
        self.assertEqual(store.restore("X", 2, ("paper", "C")), ("missing", None))
        self.assertEqual(store.restore("W", 2, ("paper", "C"), dirty=True), ("preview", second))
        for source in (None, ("other", "C"), ("paper", "D")):
            self.assertEqual(store.restore("W", 2, source), ("relocate", replace(second, position=None)))
        self.assertEqual(store.restore("W", 2, ("paper", "C")), ("restore", second))
        moved = replace(second, version="D", position="p9")
        self.assertEqual(store.save("confirm", "W", 2, moved), 3)
        self.assertEqual(store.history["W"], [first, second, moved])

    def test_selection_units(self):
        scene = Scene("甲🪴乙", 4, 1)
        self.assertTrue(scene.valid())
        for offset in (-1, 2, 5, True):
            self.assertFalse(replace(scene, focus=offset).valid())
        self.assertTrue(replace(scene, anchor=1).valid())
        self.assertFalse(replace(scene, scroll=math.inf).valid())

    def test_invalid_catalog_and_legacy(self):
        legacy, trace = Composer(chat_capability=False), Trace()
        legacy.scene = Scene("本页仍可写")
        self.assertFalse(legacy.receive(legacy.choice, ("m7",)))
        self.assertEqual(trace.submit(legacy), "blocked")
        trace.lookup("v1")
        self.assertEqual(legacy.scene, Scene("本页仍可写"))
        self.assertEqual(trace.calls, [])
        ui = Composer()
        for choice in (replace(ui.choice, generation=2), replace(ui.choice, chat="X"),
                       replace(ui.choice, scope="another"), replace(ui.choice, model="m9")):
            self.assertFalse(ui.receive(choice, ("m7",)))
        self.assertFalse(ui.receive(ui.choice, ("m7",), complete=False))
        self.assertFalse(ui.receive(ui.choice, ("m7",), now=5))
        self.assertEqual(trace.submit(ui), "blocked")
        ui.receive(ui.choice, ("m9",))
        self.assertFalse(ui.ready())
        ui.receive(ui.choice, ("m7",))
        self.assertFalse(ui.ready(now=5))
        self.assertEqual(trace.submit(ui, composing=True), "blocked")
        self.assertFalse(ui.receive(ui.choice, ("m7",), complete=False))
        self.assertFalse(ui.ready())
        self.assertEqual(trace.calls, [])
        self.assertEqual(ui.scene, Scene())

    def test_history_and_new_selection_are_independent(self):
        ui, original = Composer(), Trace()
        ui.receive(ui.choice, ("m7",))
        original.submit(ui)
        history = {"M1": original}
        ui.switch("B", "m2")
        ui.scene = Scene("新的半句话")
        before = (ui.choice, ui.scene)
        self.assertTrue(history["M1"].receipt(original.original, 2, "ack"))
        self.assertEqual(history["M1"].original.target.harness, "A")
        self.assertEqual((ui.choice, ui.scene), before)
        self.assertFalse(ui.ready())
        self.assertEqual((original.count("send"), original.count("lookup")), (1, 0))

    def test_duplicate_and_foreign_receipt(self):
        ui, trace = Composer(), Trace()
        ui.receive(ui.choice, ("m7",))
        self.assertEqual(trace.submit(ui), "unknown")
        self.assertEqual(trace.submit(ui), "unknown")
        original = trace.original
        ui.scene = Scene("改了后半句")
        self.assertEqual(trace.submit(ui), "conflict")
        for wrong in (replace(original, target=replace(original.target, chat="X")),
                      replace(original, run="T2"), replace(original, message="M2"),
                      replace(original, version="C"), replace(original, message_revision=2),
                      replace(original, request="other"), replace(original, refs=("D:1",))):
            self.assertFalse(trace.receipt(wrong, 1, "ack"))
        self.assertFalse(trace.receipt(trace.original, 1, ""))
        self.assertTrue(trace.receipt(trace.original, 3, "ack"))
        self.assertFalse(trace.receipt(trace.original, 3, "ack"))
        self.assertFalse(trace.receipt(trace.original, 2, None))
        self.assertEqual((trace.state, trace.revision, trace.count("send")), ("accepted", 3, 1))
        failed = Trace()
        self.assertEqual(failed.submit(ui, acquired=False), "not-sent")
        self.assertFalse(failed.receipt(failed.original, 1, "ack"))
        self.assertEqual(failed.submit(ui), "not-sent")
        self.assertEqual((failed.writer, failed.count("send")), (False, 0))

    def test_wait_disconnect_rule_replay(self):
        # The input ledger belongs to the mock observer, not a callable service.
        editor = Composer()
        before = (editor.choice, editor.scene)
        reports, returns, analysis = {}, {}, []
        calls = []
        waiting = False
        for event in ("waiting", "report", "disconnect", "report", "rule", "rule"):
            if event == "waiting":
                waiting = True
            elif event == "report":
                reports["B2", "C"] = "review"
                if waiting and "tool-1" not in returns:
                    calls.append(("B1", "tool-1", "B2", "C"))
                    returns["tool-1"] = "pending"
            elif event == "disconnect":
                returns["tool-1"] = "unknown"
                waiting = False
            elif "unknown" not in returns.values() and not waiting:
                analysis.append("B3")
            self.assertEqual((editor.choice, editor.scene), before)
        self.assertEqual(calls, [("B1", "tool-1", "B2", "C")])
        self.assertEqual((len(reports), returns, analysis), (1, {"tool-1": "unknown"}, []))

    def test_manifest(self):
        doc = json.loads((HERE / "contract.json").read_text(encoding="utf-8"))
        self.assertEqual(doc["baseline"], BASE)
        self.assertEqual(doc["requires"], [])
        symbols = doc["exports"]
        self.assertEqual({name for name, item in symbols.items() if item["kind"] == "action"},
                         {"ReadChat", "ChangeChat", "CreateChat", "SelectChatTarget",
                          "SaveMessage", "CorrectMessageTarget", "SaveCheckpoint", "RelocateCheckpoint"})
        for name, item in symbols.items():
            if item["kind"] == "event":
                self.assertFalse({"text", "anchor", "focus", "referenceIds"} & item["fields"].keys())
            if item["kind"] == "action":
                expected = "read" if name == "ReadChat" else "write"
                self.assertEqual((item["effect"], item["permission"]), (expected, expected))
                if expected == "write":
                    self.assertEqual(item["fields"]["requestId"], "id")
        for field in ("anchor", "focus", "scrollTop", "focusArea", "materialId", "materialVersionId", "positionId"):
            self.assertEqual(symbols["Checkpoint"]["fields"][field],
                             symbols["SaveCheckpoint"]["fields"][field])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--sources", action="store_true")
    if parser.parse_args().sources:
        compare_sources()
    unittest.main(argv=["check.py"], verbosity=2)
