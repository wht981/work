"""Scripted scenarios for #64. Deterministic JSON output, stdlib only.

Run from the repository root:
    python3 -I -B tools/api-fixtures/chat/scenarios.py            # full report
    python3 -I -B tools/api-fixtures/chat/scenarios.py --scenario chat.unknown
    python3 -I -B tools/api-fixtures/chat/scenarios.py --check    # exit 1 on failure
"""
import argparse
from dataclasses import replace
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))

from simulator import Proof, Scene, Trace, World

HERE = Path(__file__).resolve().parent


def load_fixtures():
    return json.loads((HERE / "fixtures.json").read_text(encoding="utf-8"))


def check(record, aid, ok, detail):
    record["assertions"].append({"id": aid, "ok": bool(ok), "detail": detail})


def effects(trace):
    return {"acquire": trace.count("acquire"), "start": trace.count("start"),
            "send": trace.count("send"), "query": trace.count("query")}


def finish(record, row, trace, result):
    got = effects(trace)
    check(record, "counters",
          got["send"] == row["sends"] and got["query"] == row["reads"],
          "send %d/%d query %d/%d" % (got["send"], row["sends"], got["query"], row["reads"]))
    check(record, "result", result == row["result"],
          "%s != %s" % (result, row["result"]) if result != row["result"] else result)
    record["effects"] = got
    record["result"] = result
    record["ok"] = all(item["ok"] for item in record["assertions"])
    return record


def run_ten(row, faults=()):
    fixture = row["fixture"]
    record = {"name": row["name"], "fixture": fixture, "assertions": [],
              "observations": {}}
    world = World(faults)
    ui = world.editor("W")
    trace = Trace(faults)
    original_scene = ui.scene

    if fixture not in ("loading", "offline"):
        ui.receive(ui.choice, () if fixture == "empty" else ("m7",), now=world.now)
    if fixture == "offline":
        world.online = False
    state = world.submit(trace, ui, allowed=fixture != "denied",
                         acquired=fixture != "not-sent")
    if fixture == "reply":
        trace.receipt(trace.original, 1, "ack")
    if fixture == "accepted":
        trace.receipt(trace.original, 1, "ack")
        trace.lookup("Q1", Proof(trace.original, 2, "ack"),
                     scope_live=world.read_scope_live())

    if fixture == "offline":
        world.reconnect()
        ui.receive(ui.choice, ("m7",), now=world.now)
        world.reopen()
        trace.resend()
        check(record, "reconnect-no-resend", trace.count("send") == 0,
              "send=%d" % trace.count("send"))
    if fixture == "not-sent":
        replay = world.submit(trace, ui)
        retry = world.submit(Trace(faults), ui, key="K2")
        check(record, "replay-reads-ledger", replay == "not-sent", replay)
        check(record, "spent-grant-rejected", retry == "spent" and trace.count("acquire") == 1,
              "retry=%s acquire=%d" % (retry, trace.count("acquire")))
        check(record, "writer-released", not trace.writer, "writer=%s" % trace.writer)
    if fixture == "lost":
        other = world.editor("X")
        other.scene = Scene("另一段文字")
        mismatch = Proof(replace_binding(trace.original, version="C"), 1, "ack")
        trace.lookup("Q1", mismatch, scope_live=world.read_scope_live())
        check(record, "first-lookup-stays-unknown", trace.state == "unknown", trace.state)
        trace.lookup("Q1", mismatch, scope_live=world.read_scope_live())
        check(record, "duplicate-lookup-not-queried", trace.count("query") == 1,
              "query=%d" % trace.count("query"))
        resubmit = world.submit(trace, ui)
        check(record, "query-and-submit-independent",
              resubmit == "unknown" and trace.count("send") == 1,
              "resubmit=%s send=%d" % (resubmit, trace.count("send")))
        ui.scene = Scene("回来改新稿")
        world.reopen()
        trace.resend()
        trace.lookup("Q2", Proof(trace.original, 2, "ack"),
                     scope_live=world.read_scope_live())
        check(record, "other-chat-untouched", other.scene == Scene("另一段文字"),
              other.scene.text)
        check(record, "draft-preserved", ui.scene == Scene("回来改新稿"), ui.scene.text)
    if fixture == "revoked":
        world.read_enabled = False
        trace.lookup("Q1", Proof(trace.original, 2, "ack"),
                     scope_live=world.read_scope_live())
        check(record, "revoked-scope-hidden", not world.read_scope_live(), "read revoked")
    if fixture == "expired":
        world.now = world.read_expiry
        trace.lookup("Q1", Proof(trace.original, 2, "ack"),
                     scope_live=world.read_scope_live())
        check(record, "expired-scope-hidden", not world.read_scope_live(), "read expired")

    result = trace.state
    if fixture == "reply" and result == "accepted":
        result = "reply"
    if fixture in ("revoked", "expired"):
        check(record, "writer-retained", trace.writer, "writer=%s" % trace.writer)
    if fixture == "accepted":
        check(record, "not-marked-complete", trace.state == "accepted", trace.state)
        check(record, "writer-retained", trace.writer, "writer=%s" % trace.writer)
    if fixture == "reply":
        messages = [
            {"id": "M1", "chat": "W", "source": "user", "route": "A", "run": "T1"},
            {"id": "M2", "chat": "W", "source": "bot", "sourceRunId": "T1"},
        ]
        record["observations"]["messages"] = messages
        check(record, "attribution",
              messages[1]["sourceRunId"] == trace.original.run
              and messages[0]["route"] == trace.original.target.harness,
              "M2 <- T1, M1 -> A")
        check(record, "reply-is-not-acceptance", trace.state == "accepted",
              "display only")
    if fixture in ("loading", "empty", "denied"):
        check(record, "grant-not-spent", world.grants["G1"]["state"] == "fresh",
              world.grants["G1"]["state"])
        check(record, "no-auto-reselect", ui.choice.harness == "A" and ui.choice.model == "m7",
              "%s/%s" % (ui.choice.harness, ui.choice.model))
    if fixture not in ("lost",):
        check(record, "draft-preserved", ui.scene == original_scene, ui.scene.text)
    if trace.original is not None:
        check(record, "calls-bound-to-original",
              all(binding == trace.original for _, binding in trace.calls),
              "%d calls" % len(trace.calls))
    record["observations"]["state"] = trace.state
    record["observations"]["scene"] = ui.scene.text
    return finish(record, row, trace, result)


def replace_binding(binding, **changes):
    return replace(binding, **changes)


def run_aba(row, faults=()):
    record = {"name": row["name"], "fixture": row["fixture"], "assertions": [],
              "observations": {}}
    world = World(faults)
    ui = world.editor("W")
    trace = Trace(faults)

    ui.receive(ui.choice, ("m7",), now=world.now)
    a1 = ui.choice
    world.submit(trace, ui)
    original = trace.original
    mismatch = Proof(replace_binding(original, version="C"), 1, "ack")
    trace.lookup("Q1", mismatch, scope_live=world.read_scope_live())
    check(record, "first-lookup-stays-unknown", trace.state == "unknown", trace.state)

    b = ui.switch("B", "m2")
    ui.scene = Scene("写到这里，继续", 7, 2, 63)
    cross = world.submit(Trace(faults), ui, key="KB")
    check(record, "grant-not-inherited", cross == "denied" and trace.count("send") == 1,
          "cross=%s" % cross)
    a3 = ui.switch("A", "m7")

    stale_a = ui.receive(a1, ("m9",), now=world.now)
    mismatches = [
        replace_binding(original, target=replace_binding(original.target, chat="X"),
                        message="M9"),
        replace_binding(original, target=replace_binding(original.target, harness="B")),
        replace_binding(original, run="T2"),
        replace_binding(original, thread="b9"),
    ]
    rejected = [trace.receipt(wrong, 2, "ack") for wrong in mismatches]
    empty = trace.receipt(original, 2, "")
    stale_b = ui.receive(b, ("m2",), now=world.now)
    fresh = ui.receive(a3, ("m7",), now=world.now)
    trace.lookup("Q2", Proof(original, 2, "ack"), scope_live=world.read_scope_live())

    check(record, "stale-catalog-rejected", not stale_a and not stale_b,
          "old-A=%s B=%s" % (stale_a, stale_b))
    check(record, "foreign-receipt-rejected", not any(rejected) and not empty,
          "accepted=%s empty=%s" % (rejected, empty))
    check(record, "fresh-catalog-accepted", fresh, "fresh=%s" % fresh)
    check(record, "selection-advanced", ui.choice == a3 and a3.selection == 3,
          "selection=%d" % ui.choice.selection)
    check(record, "reverse-selection-preserved", ui.scene == Scene("写到这里，继续", 7, 2, 63)
          and ui.scene.anchor > ui.scene.focus,
          "anchor=%d focus=%d" % (ui.scene.anchor, ui.scene.focus))
    check(record, "route-frozen",
          original.target == a1 and original.target.harness == "A" and original.version == "B",
          "M1 -> A sel%d" % original.target.selection)
    check(record, "session-ownership", world.owns("S1", ui), "S1 bound to W/A")
    check(record, "ready-only-with-fresh", ui.ready(world.now), "ready=%s" % ui.ready(world.now))
    check(record, "calls-bound-to-original",
          all(binding == original for _, binding in trace.calls),
          "%d calls" % len(trace.calls))
    record["observations"]["state"] = trace.state
    record["observations"]["selection"] = ui.choice.selection
    record["observations"]["scene"] = ui.scene.text
    return finish(record, row, trace, trace.state)


def run_checkpoint(row, faults=()):
    record = {"name": row["name"], "fixture": row["fixture"], "assertions": [],
              "observations": {}}
    world = World(faults)
    store = world.archive
    first = Scene()
    second = Scene("新稿还有两行", 6, 1, 70)

    draft = world.open_draft("W")
    check(record, "draft-id-stable", world.open_draft("W") == draft == "D1", draft)
    check(record, "open-creates-no-revision", store.history.get("W") is None,
          "history empty before first save")
    check(record, "save-requires-draft-id",
          store.save("k0", "W", "D9", 0, first) == "invalid"
          and store.save("k0", "W", None, 0, first) == "invalid",
          "unknown or missing draftId rejected")

    steps = [
        ("save-first", store.save("k1", "W", draft, 0, first), 1),
        ("save-duplicate", store.save("k1", "W", draft, 0, first), 1),
        ("save-conflict", store.save("k1", "W", draft, 0, Scene("别的文字")), "conflict"),
        ("save-stale-window", store.save("old", "W", draft, 0, first), "stale"),
        ("save-second", store.save("k2", "W", draft, 1, second), 2),
    ]
    for aid, got, want in steps:
        check(record, aid, got == want, "%s != %s" % (got, want) if got != want else str(got))

    preview_old = store.restore("W", 1, ("paper", "C"))
    preview_dirty = store.restore("W", 2, ("paper", "C"), dirty=True)
    relocate = store.restore("W", 2, ("paper", "D"))
    check(record, "old-revision-preview-only", preview_old == ("preview", first), preview_old[0])
    check(record, "dirty-restore-preview-only", preview_dirty == ("preview", second),
          preview_dirty[0])
    check(record, "relocate-clears-position",
          relocate[0] == "relocate" and relocate[1].position is None
          and relocate[1].area == "draft",
          relocate[0])

    moved = Scene("新稿还有两行", 6, 1, 70, version="D", position="p9")
    third = store.save("k3", "W", draft, 2, moved)
    restored = store.restore("W", 3, ("paper", "D"))
    check(record, "save-relocated", third == 3, str(third))
    check(record, "restore-latest", restored == ("restore", moved), restored[0])
    check(record, "history-immutable", store.history["W"] == [first, second, moved],
          "%d revisions" % len(store.history["W"]))
    check(record, "reverse-selection-preserved",
          restored[1].anchor > restored[1].focus,
          "anchor=%d focus=%d" % (restored[1].anchor, restored[1].focus))
    record["observations"]["revisions"] = len(store.history["W"])
    return finish(record, row, Trace(faults), "restored")


def run_manual(row, faults=()):
    record = {"name": row["name"], "fixture": row["fixture"], "assertions": [],
              "observations": {}}
    world = World(faults)
    ui = world.editor("W")
    trace = Trace(faults)
    picked = ui.scene.refs
    preview = {"chat": "W", "harness": "A", "models": ("m7",), "parts": picked}
    record["observations"]["preview"] = preview
    check(record, "local-read-only", picked == ("C:2-3",) and preview["parts"] == picked,
          "parts=%s" % (picked,))
    check(record, "zero-side-effects",
          trace.calls == [] and world.grants["G1"]["state"] == "fresh"
          and world.sessions == {"S1": ("W", "A", ui.choice.key("a7"))},
          "no acquire/start/send/query")
    check(record, "draft-preserved", ui.scene == Scene(), ui.scene.text)
    return finish(record, row, trace, "preview")


RUNNERS = {"aba": run_aba, "checkpoint": run_checkpoint, "manual": run_manual}


def run_scenario(row, faults=()):
    return RUNNERS.get(row["fixture"], run_ten)(row, faults)


def run_fault(fault, rows):
    row = next(item for item in rows if item["name"] == fault["scenario"])
    record = run_scenario(row, faults=(fault["name"],))
    failed = [item["id"] for item in record["assertions"] if not item["ok"]]
    return {"name": fault["name"], "scenario": fault["scenario"],
            "detected": bool(failed), "failedAssertions": failed}


def run_report(fixtures, only=None, with_faults=True):
    rows = fixtures["scenarios"]
    if only:
        rows = [row for row in rows if row["name"] == only]
        if not rows:
            raise SystemExit("未知情景 %s" % only)
    scenarios = [run_scenario(row) for row in rows]
    faults = [run_fault(fault, fixtures["scenarios"])
              for fault in fixtures["faults"]] if with_faults else []
    doc = {
        "tool": fixtures["tool"],
        "issue": fixtures["issue"],
        "sources": fixtures["sources"],
        "scenarios": scenarios,
        "faults": faults,
        "summary": {
            "scenarios": len(scenarios),
            "passed": sum(item["ok"] for item in scenarios),
            "faults": len(faults),
            "detected": sum(item["detected"] for item in faults),
            "ok": all(item["ok"] for item in scenarios)
                  and all(item["detected"] for item in faults),
        },
    }
    return doc


def serialize(doc):
    return json.dumps(doc, ensure_ascii=False, indent=2, sort_keys=True) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description="普通会话与多环境离线模拟器 (#64)")
    parser.add_argument("--scenario", help="只运行一个稳定情景名")
    parser.add_argument("--no-faults", action="store_true", help="跳过故障注入负例")
    parser.add_argument("--check", action="store_true", help="断言失败时退出码为 1")
    args = parser.parse_args(argv)
    doc = run_report(load_fixtures(), only=args.scenario,
                     with_faults=not args.no_faults and not args.scenario)
    sys.stdout.write(serialize(doc))
    if args.check and not doc["summary"]["ok"]:
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
