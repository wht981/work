"""Synthetic traces for #47. No desktop, account, database or transport."""
import json
import os
import re
import subprocess
import sys
import unittest
from collections import Counter
from copy import deepcopy
from pathlib import Path

SOURCES = "--sources" in sys.argv
if SOURCES:
    sys.argv.remove("--sources")
CONTRACT = json.loads(Path(__file__).with_name("contract.json").read_text())
SCENE = dict(material="paper", version="v1", revision=7, draft="接着写半句",
             selection=[4, 12, "backward"], scroll=320, focus="draft")
FLOW = {
    "pending": {"defer": "deferred", "return": "returned",
                "adopt": "adopted", "accept": "accepted"},
    "deferred": {"resume": "pending", "return": "returned"},
    "adopted": {"accept": "accepted", "return": "returned"},
}


def require(ok, error):
    if not ok:
        raise ValueError(error)


def report(event, version="C", method="trial", finding="pass", target="input"):
    return dict(source="manual", account="sample", event=event, version=version,
                target=target, criterion="enter", method=method, finding=finding)


class Trace:
    """One synthetic report and one decision point per delivery in these traces."""
    def __init__(self):
        self.data = dict(current={"input": "C", "editor": "C"}, reports={}, points={},
                         requests={}, history=[], events=[], scene=deepcopy(SCENE))
        self.access = "live"
        self.actor = "owner"
        self.supported = True

    def reopen(self):
        self.data = json.loads(json.dumps(self.data))

    def receive(self, fact):
        require(self.access == "live", "Denied")
        key = json.dumps([fact["source"], fact["account"], fact["event"]])
        reports = self.data["reports"]
        if key in reports:
            require({k: v for k, v in reports[key].items() if k != "unavailable"} == fact,
                    "SourceConflict")
            return key
        require(all(fact.values()) and fact["target"] in self.data["current"], "Clarify")
        reports[key] = deepcopy(fact)
        self.data["points"][key] = dict(rev=1, state="pending", group=key, last=None)
        self.data["events"].append(["DeliveryChanged", key, 1])
        return key

    def invalidate(self, key, expected):
        require(self.access == "live" and self.actor == "owner", "Denied")
        point = self.data["points"][key]
        require(expected == point["rev"], "RevisionConflict")
        self.data["reports"][key]["unavailable"] = True
        affected = {key}
        for decision in self.data["history"]:
            ref = decision["key"]
            if self.data["points"][ref]["last"] == decision["id"] and key in decision["basis"]:
                affected.add(ref)
        for ref in sorted(affected):
            self.data["points"][ref]["rev"] += 1
            self.data["events"].append(["EvidenceChanged", ref, self.data["points"][ref]["rev"]])

    def read(self, key):
        require(self.access == "live", "Denied")
        r = self.data["reports"][key]
        point = self.data["points"][key]
        if not self.supported or point["state"] not in CONTRACT["exports"]["DecisionPoint"]["states"]:
            return "unknown", set()
        last = point["last"]
        basis = self.data["history"][last - 1]["basis"] if last else []
        if r.get("unavailable") or any(self.data["reports"][b].get("unavailable") for b in basis):
            return "missing", set()
        if self.data["current"].get(r["target"]) != r["version"]:
            return "historical", set()
        return point["state"], set(FLOW.get(point["state"], {})) if self.actor == "owner" else set()

    def findings(self, target, version, method, criterion='enter'):
        require(self.access == "live", "Denied")
        values = {r["finding"] for r in self.data["reports"].values()
                  if not r.get("unavailable") and r["criterion"] == criterion and
                  (r["target"], r["version"], r["method"]) == (target, version, method)}
        return sorted(values) or ["unknown"]

    def freeze(self, *keys):
        return [[k, self.data["points"][k]["rev"], self.data["reports"][k]["target"],
                 self.data["reports"][k]["version"]] for k in keys]

    def write(self, request, rows, action, evidence=(), reason="", previous=None,
              scene=None, interrupt=False):
        require(self.access == "live" and self.actor == "owner", "Denied")
        require(self.supported, "Unsupported")
        body = json.dumps([self.actor, rows, action, evidence, reason, previous, scene], sort_keys=True)
        if request in self.data["requests"]:
            require(self.data["requests"][request] == body, "RequestConflict")
            return "duplicate"
        require(rows and len({r[0] for r in rows}) == len(rows), "Clarify")
        stage = deepcopy(self.data)
        if scene:
            require(all(scene[k] == stage["scene"][k] for k in ("material", "version", "revision")),
                    "SceneConflict")
            stage["scene"] = dict(scene, revision=scene["revision"] + 1)
        group = action in ("merge", "split")
        require(all(k in stage["points"] for k, *_ in rows), "Unavailable")
        require(len({stage["reports"][row[0]]["criterion"] for row in rows}) == 1, "Clarify")
        if group:
            require(len(rows) > 1 and previous is None, "Clarify")
            if action == "split":
                require(len({stage["points"][row[0]]["group"] for row in rows}) == 1, "Clarify")
        if previous is not None:
            require(len(previous) == len(rows) and reason.strip() and action in ("return", "accept", "adopt"),
                    "CorrectionRequired")
        used = set()
        for i, (key, rev, target, version) in enumerate(rows):
            p = stage["points"][key]
            r = stage["reports"][key]
            require(p["rev"] == rev, "RevisionConflict")
            require((r["target"], r["version"]) == (target, version)
                    and stage["current"].get(target) == version, "Stale")
            require(not r.get("unavailable"), "Unavailable")
            require(p["state"] in CONTRACT["exports"]["DecisionPoint"]["states"], "Unsupported")
            p["rev"] += 1
            if group:
                require(p["state"] in ("pending", "deferred"), "Closed")
                p["group"] = request if action == "merge" else key
                stage["events"].append(["DecisionPointChanged", key, p["rev"]])
                continue
            state = p["state"]
            if previous is not None:
                require(p["last"] and p["last"] == previous[i] and
                        state in ("accepted", "returned", "adopted"), "CorrectionRequired")
                state = "pending"
            require(action in FLOW.get(state, {}), "Closed")
            require(action != "resume" or not reason, "Clarify")
            require(action != "return" or reason.strip(), "Clarify")
            basis = []
            for ref in evidence:
                e = stage["reports"].get(ref)
                require(e and not e.get("unavailable"), "Unavailable")
                if all(e[k] == r[k] for k in ("target", "version", "criterion")):
                    basis.append(ref)
            if previous is not None:
                old = stage["history"][p["last"] - 1]
                require(old["action"] != action or
                        (action != "return" and set(old["basis"]) != set(basis)), "Closed")
            used.update(basis)
            if action in ("adopt", "accept"):
                require(basis, "WrongEvidence")
            if action == "accept":
                required = r.get("requiredMethod")
                require(any(stage["reports"][b]["finding"] == "pass" and
                            (not required or stage["reports"][b]["method"] == required)
                            for b in basis), "NoSupport")
                if any(e["finding"] == "fail" and not e.get("unavailable")
                       and all(e[k] == r[k] for k in ("target", "version", "criterion"))
                       for e in stage["reports"].values()):
                    require(reason.strip(), "ExplainDisagreement")
            decision = len(stage["history"]) + 1
            stage["history"].append(dict(id=decision, key=key, action=action, actor=self.actor,
                                         basis=basis, prior=p["last"], reason=reason))
            p.update(state=FLOW[state][action], last=decision)
            stage["events"].append(["DecisionRecorded", key, p["rev"]])
        require(used == set(evidence), "WrongEvidence")
        stage["requests"][request] = body
        require(not interrupt, "Interrupted")
        self.data = stage
        return "saved"


def outbound(events):
    local = {"DeliveryChanged", "EvidenceChanged", "DecisionPointChanged", "DecisionRecorded"}
    return Counter(event[0] for event in events if event[0] not in local)


def observations(t, run, receipts):
    # Read-only stand-ins. Receipt kinds here are fixture labels, not E's enum.
    facts = {r["kind"] for r in receipts if r["runId"] == run["id"]
             and r["targetVersion"] == run["targetVersion"] and r["eventId"]}
    relevant = [key for key, fact in t.data["reports"].items()
                if fact["target"] == "input" and fact["version"] == run["targetVersion"]]
    return ("taken" in facts, "terminal" in facts, bool(relevant),
            any(t.read(k)[0] == "accepted" for k in relevant))


class Examples(unittest.TestCase):
    def setUp(self):
        self.t = Trace()

    def tearDown(self):
        # Treat every event outside the local list as a forbidden effect.
        self.assertEqual(outbound(self.t.data["events"]), Counter())

    def reject(self, code, fn, *args, **kw):
        before = deepcopy(self.t.data)
        with self.assertRaisesRegex(ValueError, "^" + code + "$"):
            fn(*args, **kw)
        self.assertEqual(self.t.data, before)

    def test_four_facts_and_late_B(self):
        t = self.t
        # The first two inputs are observations from E, never inferred by I.
        run = dict(id="R", targetVersion="C")
        receipts = [dict(runId="R", targetVersion="C", kind="taken", eventId="ack"),
                    dict(runId="R", targetVersion="B", kind="terminal", eventId="late"),
                    dict(runId="other", targetVersion="C", kind="terminal", eventId="foreign")]
        self.assertEqual(observations(t, run, receipts), (True, False, False, False))
        receipts.append(dict(runId="R", targetVersion="C", kind="terminal", eventId="end"))
        self.assertEqual(observations(t, run, receipts), (True, True, False, False))
        c = t.receive(report("trial-C"))
        self.assertEqual(observations(t, run, receipts), (True, True, True, False))
        t.write("yes", t.freeze(c), "accept", [c])
        self.assertEqual(observations(t, run, receipts), (True, True, True, True))
        before = t.freeze(c)
        b = t.receive(report("late-B", "B", "automatic"))
        t.reopen()
        self.assertEqual(t.freeze(c), before)
        self.assertEqual(observations(t, dict(id="unreconciled", targetVersion="B"), []),
                         (False, False, True, False))
        self.assertEqual(t.read(c), ("accepted", set()))
        self.assertEqual(t.read(b), ("historical", set()))
        self.assertEqual(t.findings("input", "B", "automatic"), ["pass"])
        self.assertEqual(t.findings("input", "C", "automatic"), ["unknown"])
        self.assertEqual(len(t.data["history"]), 1)
        self.assertEqual(t.data["scene"], SCENE)

    def test_manual_without_run_wrong_evidence_and_missing_B(self):
        t = self.t
        c = t.receive(report("manual"))
        self.assertNotIn("runId", t.data["reports"][c])
        self.assertEqual(t.findings("input", "B", "automatic"), ["unknown"])
        for ref in (report("old", "B"), report("other", target="editor"),
                    dict(report("wrong"), criterion="layout")):
            k = t.receive(ref)
            self.reject("WrongEvidence", t.write, "bad", t.freeze(c), "accept", [k])
        self.reject("Clarify", t.write, "mixed", t.freeze(c, k), "return", reason="混合标准")
        self.reject("Stale", t.write, "old", t.freeze(c, t.receive(report("A", "A"))),
                    "return", reason="过时")
        self.reject("WrongEvidence", t.write, "empty", t.freeze(c), "accept")

    def test_scoped_source_deduplication(self):
        t = self.t
        c = t.receive(report("1"))
        t.reopen()
        self.assertEqual(t.receive(report("1")), c)
        self.reject("SourceConflict", t.receive, report("1", "B"))
        self.assertNotEqual(t.receive(dict(report("1"), account="another")), c)
        self.assertEqual(len(t.data["events"]), 2)
        self.reject("Clarify", t.receive, report("2", target="前端"))

    def test_two_returns_resume_and_queue(self):
        t = self.t
        a, b = t.receive(report("one")), t.receive(report("two", target="editor"))
        t.write("1", t.freeze(a), "return", reason="补充依据")
        t.write("2", t.freeze(b), "defer")
        t.reopen()
        self.assertEqual(t.read(a), ("returned", set()))
        self.assertEqual(t.read(b), ("deferred", {"resume", "return"}))
        self.reject("Closed", t.write, "3", t.freeze(a), "return", reason="重复")
        t.write("4", t.freeze(b), "resume")
        self.assertEqual(t.read(b)[0], "pending")
        t.write("5", t.freeze(b), "return", reason="补测")
        t.reopen()
        self.assertEqual([t.read(k) for k in (a, b)], [("returned", set())] * 2)
        self.assertEqual(t.data["scene"], SCENE)

    def test_split_contradiction_and_correct(self):
        t = self.t
        a, b = t.receive(report("one")), t.receive(report("two", finding="fail"))
        t.write("join", t.freeze(a, b), "merge")
        self.assertEqual(len({p["group"] for p in t.data["points"].values()}), 1)
        self.assertEqual(t.findings("input", "C", "trial"), ["fail", "pass"])
        t.write("apart", t.freeze(a, b), "split")
        self.assertEqual(len({p["group"] for p in t.data["points"].values()}), 2)
        self.reject("NoSupport", t.write, "bad", t.freeze(a), "accept", [b])
        self.reject("ExplainDisagreement", t.write, "bad2", t.freeze(a), "accept", [a])
        t.write("choose", t.freeze(a), "adopt", [a])
        self.assertEqual(t.read(a)[0], "adopted")
        t.write("trial", t.freeze(a), "accept", [a], "本人复现通过，另一份保留待查")
        self.reject("CorrectionRequired", t.write, "edit", t.freeze(a), "return", reason="错选", previous=[1])
        t.write("fix", t.freeze(a), "return", reason="错选", previous=[2])
        self.assertEqual([d["prior"] for d in t.data["history"]], [None, 1, 2])
        self.assertEqual(t.read(b)[0], "pending")

    def test_required_method_and_no_duplicate_return_by_correction(self):
        t = self.t
        c = t.receive(dict(report("trial"), requiredMethod="automatic"))
        self.reject("NoSupport", t.write, "manual", t.freeze(c), "accept", [c])
        auto = t.receive(report("automatic", method="automatic"))
        self.reject("Clarify", t.write, "split", t.freeze(c, auto), "split")
        t.write("passed", t.freeze(c), "accept", [auto])
        t.write("wrong", t.freeze(auto), "return", reason="报告范围不全")
        self.reject("Closed", t.write, "again", t.freeze(auto), "return",
                    reason="重复退回", previous=[2])
        t.invalidate(auto, 2)
        self.assertEqual(t.read(c), ("missing", set()))
        self.assertEqual(t.data["history"][0]["action"], "accept")

    def test_same_version_is_not_the_same_target(self):
        t = self.t
        a = t.receive(report("first"))
        b = t.receive(report("second", target="editor"))
        t.write("trial", t.freeze(a), "accept", [a])
        self.assertEqual(t.read(a)[0], "accepted")
        self.assertEqual(t.read(b)[0], "pending")
        self.reject("WrongEvidence", t.write, "reuse", t.freeze(b), "accept", [a])
        forged = t.freeze(b)
        forged[0][2] = "input"
        self.reject("Stale", t.write, "wrong-target", forged, "accept", [a])
        self.assertEqual(t.read(b)[0], "pending")
        fields = CONTRACT["imports"]["project"]["Task"]["fields"]
        self.assertEqual((fields["version"], fields["deliveryId"]), ("string?", "id?"))

    def test_batch_all_or_nothing_and_version_drift(self):
        t = self.t
        a, b = t.receive(report("x")), t.receive(report("y", target="editor"))
        pair = t.freeze(a, b)
        self.reject("WrongEvidence", t.write, "no", pair, "accept", [a])
        t.write("both", pair, "accept", [a, b])
        self.assertEqual([d["basis"] for d in t.data["history"]], [[a], [b]])
        t.data["current"]["editor"] = "D"
        self.assertEqual(t.read(a)[0], "accepted")
        self.assertEqual(t.read(b), ("historical", set()))
        self.assertEqual(t.read(t.receive(report("new", "D", target="editor")))[0], "pending")

    def test_retry_concurrency_and_lost_response(self):
        t = self.t
        a = t.receive(report("picked"))
        rows = t.freeze(a)
        self.reject("Interrupted", t.write, "1", rows, "defer", scene=SCENE, interrupt=True)
        t.write("1", rows, "defer", scene=SCENE)
        t.reopen()
        self.assertEqual(t.write("1", rows, "defer", scene=SCENE), "duplicate")
        self.reject("RequestConflict", t.write, "1", rows, "return", reason="换内容")
        self.reject("RevisionConflict", t.write, "2", rows, "return", reason="旧窗口")
        self.assertEqual((len(t.data["history"]), t.data["scene"]["revision"]), (1, 8))
        self.assertEqual([e[2] for e in t.data["events"]], [1, 2])

    def test_return_to_draft_with_missing_report(self):
        t = self.t
        a = t.receive(report("selected"))
        for change in ({"material": "another"}, {"version": "v2"}, {"revision": 6}):
            self.reject("SceneConflict", t.write, "s", t.freeze(a), "defer", scene=dict(SCENE, **change))
        t.invalidate(a, 1)
        t.reopen()
        self.assertEqual(t.read(a), ("missing", set()))
        self.assertEqual(t.findings("input", "C", "trial"), ["unknown"])
        self.reject("Unavailable", t.write, "s", t.freeze(a), "defer")
        self.assertEqual(t.data["scene"], SCENE)

    def test_revoked_expired_unknown_actor_and_old_client(self):
        t = self.t
        a = t.receive(report("1"))
        rows = t.freeze(a)
        t.write("1", rows, "defer")
        for t.access in ("revoked", "expired", "unknown"):
            self.reject("Denied", t.read, a)
            self.reject("Denied", t.write, "1", rows, "defer")
        t.access = "live"
        t.actor = "Director"
        self.reject("Denied", t.write, "2", t.freeze(a), "return", reason="越权")
        t.actor = "owner"
        t.supported = False
        self.assertEqual(t.read(a), ("unknown", set()))
        self.reject("Unsupported", t.write, "3", t.freeze(a), "resume")
        t.supported = True
        t.data["points"][a]["state"] = "future"
        self.assertEqual(t.read(a), ("unknown", set()))
        self.reject("Unsupported", t.write, "4", t.freeze(a), "resume")

    def test_manifest_and_forbidden_output_control(self):
        exports = CONTRACT["exports"]
        actions = {name: (v["effect"], v["permission"]) for name, v in exports.items()
                   if v["kind"] == "action"}
        writes = {"RegisterDelivery", "LinkEvidence", "MarkReportUnavailable",
                  "RegroupDecisionPoints", "RecordDecision"}
        self.assertEqual(actions, {"ReadDeliveries": ("read", "read"),
                                   **{name: ("write", "write") for name in writes}})
        self.assertEqual(set(exports["DecisionPoint"]["states"]),
                         set(FLOW) | {v for edges in FLOW.values() for v in edges.values()})
        for name in ("Decision", "DecisionPoint", "Evidence"):
            fields = exports[name]["fields"]
            self.assertEqual([fields[k] for k in ("targetId", "version", "criterion", "revision")],
                             ["id", "string", "string", "integer"])
        injected = ["acquire", "start", "dispatch", "publish", "query", "disclose", "analysis"]
        self.assertEqual(outbound([[name] for name in injected]), Counter(injected))

    def test_wait_disconnect_replay_no_followup(self):
        t = self.t
        waiting = dict(run="B1", tool="tool1", live=True, allowed=True)
        attempts = {}
        runs = ["B1", "B2"]
        calls = Counter()

        def deliver(fact, tool):
            ref = t.receive(fact)
            slot = (waiting["run"], tool)
            if (tool == waiting["tool"] and waiting["live"] and waiting["allowed"]
                    and slot not in attempts and t.read(ref)[0] not in ("historical", "missing", "unknown")):
                attempts[slot] = (ref, "unknown")
                calls["originalTool"] += 1
            return ref

        r = report("review")
        key = deliver(r, "tool1")
        waiting["live"] = False
        t.reopen()
        deliver(r, "tool1")
        waiting["live"] = True
        deliver(r, "tool1")  # replay the same rule after reconnection
        self.assertEqual(attempts, {("B1", "tool1"): (key, "unknown")})
        self.assertEqual((calls, runs), ({"originalTool": 1}, ["B1", "B2"]))
        self.assertEqual(len(t.data["reports"]), 1)
        self.assertEqual(t.read(key)[0], "pending")
        deliver(report("different"), "tool1")
        t.data["current"]["input"] = "D"
        deliver(report("revised", version="D"), "tool1")
        self.assertEqual(calls, {"originalTool": 1})
        waiting.update(allowed=False, tool="tool2")
        deliver(report("withdrawn", version="D"), "tool2")
        self.assertEqual(calls, {"originalTool": 1})

    def test_projection_gap_duplicate_and_revoke(self):
        t = self.t
        a = t.receive(report("visible"))
        t.write("wait", t.freeze(a), "defer")
        t.write("back", t.freeze(a), "resume")
        events = t.data["events"]
        seen, reads = 0, 0
        for _, key, rev in (events[0], events[2], events[2], events[1]):
            if rev <= seen:
                continue
            if rev != seen + 1:
                reads += 1
                seen = t.data["points"][key]["rev"]
            else:
                seen = rev
        self.assertEqual((seen, reads, t.read(a)[0]), (3, 1, "pending"))
        t.access = "revoked"
        self.reject("Denied", t.read, a)


    def test_withdrawal_never_reactivates_on_replay(self):
        t = self.t
        a = t.receive(report("original"))
        t.write("decision", t.freeze(a), "accept", [a])
        self.reject("RevisionConflict", t.invalidate, a, 1)
        t.invalidate(a, 2)
        t.reopen()
        self.assertEqual(t.receive(report("original")), a)
        self.assertEqual(t.read(a), ("missing", set()))
        self.assertEqual(t.data["history"][0]["action"], "accept")
        self.assertEqual(t.data["events"][-1], ["EvidenceChanged", a, 3])
        self.assertEqual(t.findings("input", "C", "trial"), ["unknown"])

    def test_chat_observations_do_not_create_deliveries(self):
        for name, (sends, reads, result) in CHAT.items():
            with self.subTest(name=name):
                t = Trace()
                receipts = ([dict(runId="R", targetVersion="C", eventId="ack", kind="taken")]
                            if result == "accepted" else [])
                observed = observations(t, dict(id="R", targetVersion="C"), receipts)
                self.assertEqual(observed, (result == "accepted", False, False, False))
                self.assertEqual((outbound(t.data["events"]), t.data["scene"]), ({}, SCENE))
                self.assertIn((sends, reads), ((0, 0), (1, 0), (1, 2)))


# Counts are frozen upstream observations, not calls made by the delivery domain.
CHAT = {
    "chat.ready": (1, 0, "reply"), "chat.loading": (0, 0, "blocked"),
    "chat.empty": (0, 0, "blocked"), "chat.offline": (0, 0, "blocked"),
    "chat.denied": (0, 0, "blocked"), "chat.not-sent": (0, 0, "not-sent"),
    "chat.unknown": (1, 2, "accepted"), "chat.revoked": (1, 0, "unknown"),
    "chat.expired": (1, 0, "unknown"), "chat.accepted": (1, 0, "accepted"),
}


if SOURCES:
    def show(sha, path):
        return subprocess.check_output(
            ["git", "--no-pager", "show", sha + ":" + path],
            cwd=Path(__file__).resolve().parent,
            env=dict(os.environ, GIT_ALLOW_PROTOCOL="", GIT_NO_LAZY_FETCH="1",
                     GIT_TERMINAL_PROMPT="0"), text=True)


    class Sources(unittest.TestCase):
        def test_fixed_chat_observations(self):
            js = show("9ab0a44ac8db72c582817d863c88cae1ae0a1e90",
                      "engineering/p0/D/collab/chat.js")
            rows = re.findall(r"id:'(chat[.][^']+)'.*?expect:[{]sends:(\d+),reads:(\d+),result:'([^']+)'",
                              js, re.S)
            self.assertEqual(len(rows), 10)
            self.assertEqual({k: (int(s), int(q), v) for k, s, q, v in rows}, CHAT)
            table = show(CONTRACT["baseline"], "design/api/v0.1/SCENARIOS.md")
            cases = [[c.strip() for c in row.split("|")[1:-1]]
                     for row in table.splitlines() if row.startswith("| chat.")]
            self.assertEqual(len(cases), 10)
            self.assertEqual({row[0]: (int(row[6]), int(row[7]), row[8]) for row in cases}, CHAT)
            self.assertTrue(all(row[10:] == ["—", "—"] for row in cases))

        def test_v1_scope(self):
            api = show("aee9452f84f7c0d8e9968096660c258853b4c0bc", "contracts/API.md")
            self.assertEqual(set(re.findall(r"^[|] `([a-z_]+)` [|]", api, re.M)),
                             {"read", "select_report", "save", "finish"})
            for field in ("current_version", "queue_pending", "can_resume", "all_returned"):
                self.assertIn(field, api)


if __name__ == "__main__":
    unittest.main(verbosity=2)
