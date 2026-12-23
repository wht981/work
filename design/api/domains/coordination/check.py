"""Synthetic traces only. No product imports, clients, filesystem writes or timeouts."""
import json
import os
import re
import subprocess
import sys
import unittest
from copy import deepcopy
from graphlib import CycleError, TopologicalSorter
from pathlib import Path

HERE = Path(__file__).resolve().parent
BASE = "9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0"
PICKER = "9ab0a44ac8db72c582817d863c88cae1ae0a1e90"
SOURCES = "--sources" in sys.argv
if SOURCES:
    sys.argv.remove("--sources")


def source(rev, path):
    # Fixed local blobs only. Never run a peer's code or fetch missing objects.
    return subprocess.check_output(
        ["git", "show", rev + ":" + path], cwd=HERE, encoding="utf-8",
        env=dict(os.environ, GIT_NO_LAZY_FETCH="1", GIT_ALLOW_PROTOCOL="")
    )


def rows(name):
    for line in source(BASE, "design/api/v0.1/" + name + ".md").splitlines():
        if line.startswith("| "):
            yield [part.strip() for part in line.strip("|").split("|")]


class Membership:
    """One synthetic container version. A projection reads the same endpoint pair."""
    def __init__(self):
        self.edges = {}
        self.requests = {}
        self.events = []

    def set(self, key, request, present, expected, container_revision=4, manage=True):
        if not manage:
            return "denied"
        subject, _, container, _ = key
        if subject not in ("User", "Bot") or container not in ("Team", "Chat", "Project"):
            return "invalid"
        frozen = (key, present, expected, container_revision)
        if request in self.requests:
            saved, result = self.requests[request]
            return result if saved == frozen else "conflict"
        current, revision = self.edges.get(key, (False, 0))
        if revision != expected or container_revision != 4:
            return "stale"
        if current != present:
            revision += 1
            self.edges[key] = present, revision
            self.events.append((key, revision))
        self.requests[request] = frozen, revision
        return revision


class Role:
    """One user and scope. The revision of the seat survives a vacancy."""
    def __init__(self):
        self.bots = {"d": "enabled", "r": "enabled"}
        self.config = {"d": 1, "r": 1}
        self.private = {"d": {"m": ("source-C", "scope-A", 4)}, "r": {}}
        self.director = "d"
        self.revision = 1
        self.pending = {"issue-C"}
        self.until = 0
        self.decisions = []

    def change(self, bot, expected):
        if expected != self.revision:
            return "conflict"
        if bot is not None and self.bots.get(bot) != "enabled":
            return "denied"
        self.director = bot
        self.revision += 1
        return "saved"

    def state(self, bot, target, unresolved=False):
        if target == "deleted":
            if unresolved or self.director == bot or self.bots[bot] != "disabled":
                return "blocked"
            self.private.pop(bot)
        elif self.bots[bot] == "deleted":
            return "denied"
        self.bots[bot] = target
        if self.director == bot:
            self.revision += 1  # invalidate pending suggestions, including disable/enable
        return "saved"

    def memory(self, bot, scope, now, readable):
        return [key for key, (src, allowed, expiry) in self.private[bot].items()
                if src in readable and allowed == scope and now < expiry]

    def snapshot(self):
        return self.director, self.revision, self.config.get(self.director)

    def suggest(self, snapshot, now, visible=True):
        if (snapshot != self.snapshot() or self.bots.get(self.director) != "enabled"
                or not visible or now < self.until or not self.pending):
            return []
        return sorted(self.pending)


def acyclic(steps):
    if any(parent not in steps for deps in steps.values() for parent in deps):
        return False
    try:
        TopologicalSorter(steps).prepare()
    except CycleError:
        return False
    return True


class Proposal:
    """Local choice and its revision, independent of execution approval."""
    def __init__(self, role, expires):
        self.author = role.snapshot()
        self.expires = expires
        self.state = "open"
        self.revision = 1
        self.events = []

    def change(self, choice, expected, role, now, human=True):
        if not human:
            return "denied"
        if self.revision != expected or self.state in ("stale", "withdrawn"):
            return "conflict"
        if now >= self.expires or self.author != role.snapshot():
            self.state = "stale"
        elif choice == "select" and self.state == "open":
            self.state = "selected"
        elif choice == "withdraw":
            self.state = "withdrawn"
        else:
            return "invalid"
        self.revision += 1
        self.events.append((self.revision, self.state))
        return self.state

    def ready(self, role, now):
        return (self.state == "selected" and self.author == role.snapshot()
                and role.bots.get(role.director) == "enabled" and now < self.expires)


class Trace:
    """Observable consequences in one synthetic scope, with an already sent draft."""
    def __init__(self, path="B"):
        self.path = path
        self.runs = {"C0": None} if path == "C" else {}
        self.runs[path + "1"] = "C0" if path == "C" else None
        self.sent = list(self.runs)
        self.sessions = {"S1": "W"}
        self.scene = ("W", "S1", "论文@7", "还有半句", (5, 1))
        self.step = None
        self.status = None
        self.balance = 2
        self.left = 2
        self.depth_limit = 2
        self.ancestors = ["draft"]
        self.version = "C"
        self.allowed = {"execute", "isolate", "read", "disclose", "return", "query", "write"}
        self.applies = 0
        self.return_queries = []
        self.return_requests = {}
        self.return_target = None
        self.return_revision = 0
        self.can_query_return = True
        self.query_expired = False
        self.payloads = []
        self.tool = "waiting" if path == "B" else "closed"
        self.original = ("B1", "call-1", "connection-1")
        self.returns = []
        self.report = None
        self.follow = None
        self.forked = False

    def reserve(self, action):
        if (action in self.ancestors or len(self.ancestors) >= self.depth_limit
                or self.left <= 0 or self.balance < 1):
            return False
        self.balance -= 1
        self.left -= 1
        return True

    def review(self, key="step-2", trusted=True, artifact="C", target="OpenCode",
               outcome="accepted", native="S2"):
        if not trusted or "read" not in self.allowed:
            return "denied"
        frozen = (key, self.path, target, artifact)
        if self.step:
            if key != self.step[0]:
                return "clarify"  # same intended review, different submission
            return self.status if self.step == frozen else "conflict"
        if not artifact:
            return "waiting"
        if (artifact != self.version or target != "OpenCode"
                or not {"execute", "isolate", "disclose"} <= self.allowed
                or not self.reserve("review")):
            return "denied"
        self.step = frozen
        run = self.path + "2"
        self.runs[run] = {"B": "B1", "C": "C0", "D": None}[self.path]
        self.applies += 1
        self.status = "unknown"
        if outcome == "no-instance":
            self.status = "not-sent"
        else:
            self.sent.append(run)
            self.payloads.append((artifact, "问题", "只读"))
            if outcome == "accepted" and native and native not in self.sessions:
                self.sessions[native] = "W"
                self.status = "accepted"
        return self.status

    def deliver(self, run="B2", version="C", report="report-C"):
        if (not self.step or run != self.path + "2" or version != self.step[3]
                or self.status != "accepted"):
            return "unverified"
        fact = (run, version, report)
        if self.report:
            return "duplicate" if self.report == fact else "conflict"
        self.report = fact
        return "saved"

    def read(self):
        return self.report if "read" in self.allowed else None

    def respond(self, channel, ack=True):
        if not self.read() or self.tool != "waiting":
            return
        if (channel != self.original or "return" not in self.allowed
                or self.version != self.report[1]):
            self.tool = "unavailable"
            return
        self.tool = "unknown"  # reserve before I/O, never reopen on lost ACK
        # One delivery per report in this fixture. Keep the original route across restarts.
        self.return_target = (*channel, self.report[0], "delivery-C", self.report[1])
        self.return_revision = 1
        self.returns.append((channel, self.report))
        if ack:
            self.tool = "received"
            self.return_revision += 1

    def end_call(self):
        # The source Run can finish after a lost return ACK. Ending the call
        # cannot convert an uncertain/received return to a fresh opportunity.
        if self.tool == "waiting":
            self.tool = "closed"

    def reconcile_return(self, request_id, return_id, expected, proof=None):
        """One synthetic ToolReturn. The caller supplies no channel or Run ID."""
        if "read" not in self.allowed:
            return "denied"
        if self.step and request_id == self.step[0]:
            return "conflict"
        request = (return_id, expected)
        if request_id in self.return_requests:
            return self.tool if self.return_requests[request_id] == request else "conflict"
        if return_id != "return-1" or not self.returns:
            return "missing"
        if (self.tool != "unknown" or self.return_revision != expected
                or not self.return_target or not self.can_query_return
                or "query" not in self.allowed or self.query_expired):
            return self.tool
        self.return_requests[request_id] = request
        self.return_queries.append(self.return_target)
        # Only a verified acknowledgement for the frozen target is conclusive.
        if proof == ("received", self.return_target):
            self.tool = "received"
            self.return_revision += 1
        return self.tool

    def analyze(self, trigger, version="C", busy=False, authorized=True):
        if not self.read() or not authorized or trigger not in ("user", "rule:7:tick:3", "rule:7:tick:4"):
            return "denied"
        if self.follow:
            return "existing" if self.follow == (trigger, version) else "conflict"
        if (self.tool != "closed" or self.report[1] != version or self.version != version
                or busy or self.sessions.get("S1") != "W"
                or not {"execute", "write", "disclose"} <= self.allowed
                or not self.reserve("analysis")):
            return "denied"
        self.follow = (trigger, version)
        self.runs["B3"] = None
        self.sent.append("B3")
        return "created"

    def fork(self, confirmed, exact=True, native="S3"):
        if (not confirmed or not exact or not self.read() or self.forked
                or not {"isolate", "execute", "disclose"} <= self.allowed):
            return
        self.forked = True
        if native and native not in self.sessions:
            self.sessions[native] = "follow-up"

    def counts(self):
        return (len(set(self.sessions.values())), len(self.sessions),
                int(bool(self.read())), len(self.returns), len(self.runs), len(self.sent))


# Expected cumulative observations, independent of the transition rules.
REVIEWS = [
    ("B", "正常", 2, 2, "B1", "已受理"),
    ("C", "正常", 3, 3, "C0", "已受理"),
    ("D", "正常", 2, 2, "无", "已受理"),
    ("B", "只有回复文字", 1, 1, "—", "缺提议"),
    ("B", "伪造发起方", 1, 1, "—", "拒绝"),
    ("C", "还没有稿件版本", 2, 2, "—", "等待"),
    ("D", "许可撤回", 1, 1, "—", "拒绝"),
    ("B", "委托达到深度上限", 1, 1, "—", "拒绝"),
    ("C", "预算不足", 2, 2, "—", "拒绝"),
    ("B", "重放相同工具提议", 2, 2, "B1", "已受理"),
    ("D", "重放同一步骤", 2, 2, "无", "已受理"),
    ("C", "登记后申请实例失败", 3, 2, "C0", "确定未发"),
    ("B", "断线后重放提议", 2, 2, "B1", "结果未知"),
]

RETURNS = [
    ("仅受理", 1, 2, 0, "无", 2),
    ("原工具等待", 1, 2, 1, "B1 原工具", 2),
    ("报告重复到达", 1, 2, 1, "B1 原工具", 2),
    ("原运行结束", 1, 2, 1, "无", 2),
    ("用户要求接续", 1, 2, 1, "B3 新派发", 3),
    ("已授权规则重复触发", 1, 2, 1, "B3 新派发", 3),
    ("交还结果未知", 1, 2, 1, "待核对", 2),
    ("披露许可撤回", 1, 2, 1, "无", 2),
    ("S1 被占用", 1, 2, 1, "无", 2),
    ("已换成 D 版", 1, 2, 1, "无", 2),
    ("明确分叉跟进", 2, 3, 1, "无", 2),
]


class Checks(unittest.TestCase):
    def test_manifest(self):
        spec = json.loads((HERE / "contract.json").read_text())
        self.assertEqual(spec["baseline"], BASE)
        self.assertEqual(spec["modules"], [3, 13])
        execution = spec["imports"]["execution"]
        for action, target in (("ReconcileRun", "runId"), ("ReconcileToolReturn", "returnId")):
            self.assertEqual(execution.get(action), {
                "kind": "action", "effect": "query", "permission": "external_read",
                "fields": {"requestId": "id", target: "id", "expectedRevision": "integer"},
            })
        self.assertEqual(execution["ToolReturn"]["fields"]["routeId"], "id")
        exports = spec["exports"]
        self.assertEqual(set(exports["Bot"]["states"]), {"enabled", "disabled", "deleted"})
        self.assertEqual(exports["Bot"]["fields"]["configVersion"], "integer")
        for name, item in exports.items():
            if item["kind"] == "action":
                effect = "read" if name == "ReadCoordination" else "write"
                self.assertEqual((item["effect"], item["permission"]), (effect, effect))
                if effect == "write":
                    self.assertEqual(item["fields"]["requestId"], "id")
                    self.assertEqual(item["fields"]["expectedRevision"], "integer")
            if item["kind"] == "event":
                self.assertTrue({"eventId", "revision", "at"} <= item["fields"].keys())

    def test_project_membership(self):
        action = json.loads((HERE / "contract.json").read_text())["exports"]["SetParticipation"]
        self.assertEqual(action["fields"]["containerRevision"], "integer")
        m = Membership()
        key = ("Bot", "R", "Project", "P")
        self.assertEqual(m.set(key, "join", True, 0, manage=False), "denied")
        self.assertEqual(m.set(key, "join", True, 0, container_revision=3), "stale")
        for other in (("Team", "R", "Project", "P"), ("Bot", "R", "Task", "P")):
            self.assertEqual(m.set(other, "join", True, 0), "invalid")
        self.assertEqual(m.set(key, "join", True, 0), 1)
        self.assertEqual(m.set(key, "same", True, 1), 1)
        self.assertEqual(m.set(key, "join", False, 1), "conflict")
        self.assertEqual(m.set(key, "leave", False, 1), 2)
        self.assertEqual(m.set(key, "join", True, 0), 1)
        self.assertEqual(m.set(key, "old-window", True, 1), "stale")
        self.assertEqual(m.edges, {key: (False, 2)})
        self.assertEqual(m.events, [(key, 1), (key, 2)])
        for subject in ("User", "Bot"):
            for container in ("Team", "Chat", "Project"):
                pair = (subject, "H", container, "W")
                self.assertEqual(m.set(pair, subject + container, True, 0), 1)

    def test_role_and_memory(self):
        r = Role()
        first = r.snapshot()
        r.until = 3
        self.assertEqual(r.suggest(first, 2), [])
        self.assertEqual(r.suggest(first, 3), ["issue-C"])
        self.assertEqual(r.suggest(first, 3, visible=False), [])
        r.config["d"] += 1
        self.assertEqual(r.suggest(first, 3), [])
        current = r.snapshot()
        self.assertEqual(r.state("d", "disabled"), "saved")
        self.assertEqual(r.suggest(r.snapshot(), 3), [])
        self.assertEqual(r.state("d", "deleted"), "blocked")
        self.assertEqual(r.state("d", "enabled"), "saved")
        self.assertEqual(r.suggest(current, 3), [])
        self.assertEqual(r.change("r", 1), "conflict")
        self.assertEqual(r.change("r", r.revision), "saved")
        self.assertEqual(r.suggest(r.snapshot(), 3), ["issue-C"])
        self.assertEqual(r.private["r"], {})
        for scope, now, readable, expected in [
                ("scope-A", 3, {"source-C"}, ["m"]), ("scope-B", 3, {"source-C"}, []),
                ("scope-A", 4, {"source-C"}, []), ("scope-A", 3, set(), [])]:
            self.assertEqual(r.memory("d", scope, now, readable), expected)
        r.state("d", "disabled")
        self.assertEqual(r.state("d", "deleted", unresolved=True), "blocked")
        self.assertEqual(r.state("d", "deleted"), "saved")
        self.assertNotIn("d", r.private)
        self.assertEqual(r.state("d", "enabled"), "denied")
        self.assertEqual(r.change(None, r.revision), "saved")
        self.assertEqual(r.suggest(r.snapshot(), 4), [])
        self.assertEqual((r.pending, r.decisions), ({"issue-C"}, []))

    def test_choice_is_not_a_grant(self):
        role = Role()
        p = Proposal(role, expires=5)
        t = Trace("C")
        self.assertEqual(p.change("select", 1, role, 2, human=False), "denied")
        self.assertEqual(p.change("select", 1, role, 2), "selected")
        self.assertTrue(p.ready(role, 2))
        self.assertEqual(p.change("withdraw", 1, role, 2), "conflict")
        t.allowed.remove("execute")
        self.assertEqual(t.review(), "denied")
        self.assertEqual((t.sent, t.applies, t.balance), (["C0", "C1"], 0, 2))
        self.assertEqual(p.change("withdraw", 2, role, 3), "withdrawn")
        self.assertFalse(p.ready(role, 3))
        self.assertEqual(p.events, [(2, "selected"), (3, "withdrawn")])
        self.assertEqual(p.change("select", 3, role, 4), "conflict")
        expired = Proposal(role, expires=5)
        self.assertEqual(expired.change("select", 1, role, 5), "stale")
        old = Proposal(role, expires=8)
        role.change("r", 1)
        self.assertEqual(old.change("select", 1, role, 6), "stale")
        self.assertEqual(role.decisions, [])

    def test_paths(self):
        labels = {"accepted": "已受理", "waiting": "等待", "denied": "拒绝",
                  "not-sent": "确定未发", "unknown": "结果未知", None: "缺提议"}
        for path, case, runs, sends, parent, result in REVIEWS:
            with self.subTest(case=case, path=path):
                t = Trace(path)
                if case == "许可撤回":
                    t.allowed.remove("execute")
                if case == "委托达到深度上限":
                    t.depth_limit = 1
                if case == "预算不足":
                    t.balance = 0
                outcome = {"登记后申请实例失败": "no-instance", "断线后重放提议": "lost"}
                status = None
                if case != "只有回复文字":
                    status = t.review(trusted=case != "伪造发起方",
                                      artifact=None if case == "还没有稿件版本" else "C",
                                      outcome=outcome.get(case, "accepted"))
                if "重放" in case:
                    self.assertEqual(t.review(), status)
                self.assertEqual((len(t.runs), len(t.sent), t.runs.get(path + "2", "—") or "无",
                                  labels[status]), (runs, sends, parent, result))
                self.assertEqual(t.applies, int(parent != "—"))

    def test_returns(self):
        for case, chats, sessions, visible, route, runs in RETURNS:
            with self.subTest(case=case):
                t = Trace()
                before = t.scene
                t.review()
                if case != "仅受理":
                    t.deliver()
                if case in ("原运行结束", "用户要求接续", "已授权规则重复触发", "S1 被占用", "明确分叉跟进"):
                    t.end_call()
                if case == "披露许可撤回":
                    t.allowed.remove("return")
                if case == "已换成 D 版":
                    t.version = "D"
                t.respond(t.original, ack=case != "交还结果未知")
                if case == "报告重复到达":
                    self.assertEqual(t.deliver(), "duplicate")
                    t.respond(t.original)
                if case in ("用户要求接续", "S1 被占用"):
                    t.analyze("user", busy=case == "S1 被占用")
                if case == "已授权规则重复触发":
                    self.assertEqual(t.analyze("rule:7:tick:3"), "created")
                    t = deepcopy(t)
                    self.assertEqual(t.analyze("rule:7:tick:3"), "existing")
                    self.assertEqual(t.analyze("rule:7:tick:3", "D"), "conflict")
                t.fork(case == "明确分叉跟进")
                actual = {"received": "B1 原工具", "unknown": "待核对"}.get(t.tool, "无")
                if t.follow:
                    actual = "B3 新派发"
                    self.assertIsNone(t.runs["B3"])
                self.assertEqual(actual, route)
                returns = int(route in ("B1 原工具", "待核对"))
                self.assertEqual(t.counts(), (chats, sessions, visible, returns, runs, runs))
                self.assertEqual(t.scene, before)
                self.assertEqual(t.sessions["S2"], "W")
                self.assertEqual(t.payloads, [("C", "问题", "只读")])
                if visible:
                    self.assertEqual(t.read(), ("B2", "C", "report-C"))


    def test_lost_tool_ack_then_rule_replay(self):
        t = Trace()
        before = t.scene
        t.review()
        self.assertEqual(t.counts(), (1, 2, 0, 0, 2, 2))
        t.deliver()
        self.assertEqual(t.read()[2], "report-C")
        t.respond(t.original, ack=False)
        t.end_call()
        for _ in range(2):
            t = deepcopy(t)  # restart with the committed observations
            self.assertEqual(t.deliver(), "duplicate")
            t.respond(t.original)
            self.assertEqual(t.analyze("rule:7:tick:3"), "denied")
            self.assertEqual(t.analyze("rule:7:tick:4"), "denied")
            self.assertEqual(t.analyze("user"), "denied")
            self.assertEqual(t.review(), "accepted")
            self.assertEqual(t.tool, "unknown")
            self.assertEqual(t.counts(), (1, 2, 1, 1, 2, 2))
        self.assertEqual(t.return_queries, [])
        self.assertEqual(t.reconcile_return("q1", "return-1", 1, ("accepted", "B1")), "unknown")
        t = deepcopy(t)
        ack = ("received", t.return_target)
        self.assertEqual(t.reconcile_return("q1", "return-1", 1, ack), "unknown")
        self.assertEqual(t.reconcile_return("q1", "return-1", 2), "conflict")
        t.allowed.remove("query")
        self.assertEqual(t.reconcile_return("q2", "return-1", 1, ack), "unknown")
        self.assertEqual(t.return_queries, [("B1", "call-1", "connection-1", "B2", "delivery-C", "C")])
        self.assertEqual(t.return_revision, 1)
        self.assertEqual(t.counts(), (1, 2, 1, 1, 2, 2))
        self.assertEqual(t.scene, before)
        self.assertEqual(t.balance, 1)

    def test_reconcile_tool_return(self):
        t = Trace()
        t.review()
        t.deliver()
        t.respond(t.original, ack=False)
        t.end_call()
        t = deepcopy(t)
        target = ("B1", "call-1", "connection-1", "B2", "delivery-C", "C")
        ack = ("received", target)
        before = deepcopy((t.runs, t.status, t.sent, t.sessions, t.returns, t.balance, t.scene))
        self.assertEqual(t.reconcile_return("step-2", "return-1", 1, ack), "conflict")
        self.assertEqual(t.reconcile_return("wrong-id", "B1", 1, ack), "missing")
        self.assertEqual(t.reconcile_return("old", "return-1", 0, ack), "unknown")
        self.assertEqual(t.return_queries, [])
        for i in range(len(target)):
            wrong = list(target)
            wrong[i] = "unrelated"
            self.assertEqual(t.reconcile_return("bad-" + str(i), "return-1", 1,
                                                ("received", tuple(wrong))), "unknown")
        self.assertEqual(t.reconcile_return("ended", "return-1", 1, ("succeeded", "B1")), "unknown")
        self.assertEqual(t.reconcile_return("shown", "return-1", 1, t.read()), "unknown")
        self.assertEqual(t.return_revision, 1)
        self.assertEqual(t.reconcile_return("match", "return-1", 1, ack), "received")
        self.assertEqual(t.reconcile_return("done", "return-1", 2), "received")
        self.assertEqual(t.return_queries, [target] * (len(target) + 3))
        self.assertEqual(t.return_revision, 2)
        t.respond(t.original)
        self.assertEqual(t.analyze("rule:7:tick:3"), "denied")
        self.assertEqual((t.runs, t.status, t.sent, t.sessions, t.returns, t.balance, t.scene), before)

    def test_return_query_requires_live_authority(self):
        for missing in ("read", "query", "expired", "capability", "route"):
            with self.subTest(missing=missing):
                t = Trace()
                t.review()
                t.deliver()
                t.respond(t.original, ack=False)
                ack = ("received", t.return_target)
                if missing == "expired":
                    t.query_expired = True
                elif missing == "capability":
                    t.can_query_return = False
                elif missing == "route":
                    t.return_target = None
                else:
                    t.allowed.remove(missing)
                self.assertEqual(t.reconcile_return("q", "return-1", 1, ack),
                                 "denied" if missing == "read" else "unknown")
                self.assertEqual((t.return_queries, t.tool, t.return_revision), ([], "unknown", 1))
                self.assertEqual((len(t.runs), len(t.sent), len(t.returns)), (2, 2, 1))

    def test_bounds_and_conflicts(self):
        self.assertTrue(acyclic({"write": [], "review": ["write"]}))
        for graph in [{"r": ["r"]}, {"a": ["b"], "b": ["a"]}, {"r": ["missing"]}]:
            self.assertFalse(acyclic(graph))
        for missing in ("isolate", "execute", "disclose", "read", "count", "cycle"):
            t = Trace()
            if missing == "count":
                t.left = 0
            elif missing == "cycle":
                t.ancestors = ["review"]
            else:
                t.allowed.remove(missing)
            self.assertEqual(t.review(), "denied")
            self.assertEqual((t.applies, t.balance, t.sent), (0, 2, ["B1"]))
        t = Trace()
        self.assertEqual(t.review(outcome="lost"), "unknown")
        self.assertEqual(t.review(key="other-path"), "clarify")
        self.assertEqual(t.review(artifact="D"), "conflict")
        self.assertEqual(t.review(target="Codex"), "conflict")
        t.allowed.remove("read")
        self.assertEqual(t.review(), "denied")
        self.assertEqual((t.applies, t.balance, len(t.sent)), (1, 1, 2))

    def test_evidence_and_authority(self):
        t = Trace()
        self.assertEqual(t.review(native="S1"), "unknown")
        self.assertEqual(t.deliver(), "unverified")
        self.assertEqual(t.review(), "unknown")
        self.assertEqual(t.sessions, {"S1": "W"})
        t = Trace()
        t.review()
        self.assertEqual(t.deliver("other"), "unverified")
        self.assertEqual(t.deliver(version="B"), "unverified")
        t.deliver()
        self.assertEqual(t.deliver(report="changed"), "conflict")
        for index in range(3):
            changed = deepcopy(t)
            wrong = list(t.original)
            wrong[index] = "other"
            changed.respond(tuple(wrong))
            changed.respond(t.original)
            self.assertEqual(changed.analyze("rule:7:tick:3"), "denied")
            self.assertEqual(changed.counts(), (1, 2, 1, 0, 2, 2))
        for missing in ("read", "execute", "disclose", "write", "owner", "rule", "budget"):
            closed = deepcopy(t)
            closed.end_call()
            if missing == "owner":
                closed.sessions["S1"] = "other"
            elif missing == "budget":
                closed.balance = 0
            else:
                closed.allowed.discard(missing)
            self.assertEqual(closed.analyze("rule:7:tick:3", authorized=missing != "rule"), "denied")
            self.assertEqual(len(closed.sent), 2)
        t.respond(t.original)
        t.end_call()
        self.assertEqual(t.analyze("user"), "denied")
        t.allowed.remove("read")
        self.assertIsNone(t.read())
        self.assertEqual(t.analyze("user"), "denied")

    def test_fork_needs_explicit_scope_and_independent_identity(self):
        t = Trace()
        t.review()
        t.deliver()
        t.fork(False)
        t.fork(True, exact=False)
        self.assertFalse(t.forked)
        for native in (None, "S1", "S2"):
            attempt = deepcopy(t)
            attempt.fork(True, native=native)
            attempt.fork(True)
            self.assertEqual(attempt.sessions, {"S1": "W", "S2": "W"})
        t.fork(True)
        t.fork(True, native="S4")
        self.assertEqual(t.sessions, {"S1": "W", "S2": "W", "S3": "follow-up"})
        self.assertEqual(t.sent, ["B1", "B2"])


# No coordination, Bot or Director in these ordinary Chat fixtures.
def ordinary(case):
    sends = reads = 0
    result = "blocked"
    if case in ("ready", "accepted", "unknown", "revoked", "expired"):
        sends += 1
        result = {"ready": "reply", "accepted": "accepted"}.get(case, "unknown")
        if case == "unknown":
            for reply in ("unknown", "accepted"):
                reads += 1
                result = reply
    elif case == "not-sent":
        result = "not-sent"
    return sends, reads, result


if SOURCES:
    class Sources(unittest.TestCase):
        def test_fixed_tables(self):
            table = list(rows("COORDINATION"))
            actual = [row for row in table if len(row) == 6 and row[0] in ("B", "C", "D")]
            self.assertEqual(actual, [list(map(str, row)) for row in REVIEWS])
            returned = [row for row in table if len(row) == 6 and row[1].isdigit()]
            self.assertEqual(returned, [list(map(str, row)) for row in RETURNS])

        def test_ordinary_chat(self):
            picker = source(PICKER, "engineering/p0/D/collab/chat.js")
            samples = re.findall(r"id:'(chat\.[\w-]+)'.*?expect:\{sends:(\d+),reads:(\d+),result:'([\w-]+)'",
                                 picker, re.S)
            expected = [(i, int(s), int(q), r) for i, s, q, r in samples]
            self.assertEqual(len(expected), 10)
            self.assertEqual(len({row[0] for row in expected}), 10)
            proposed = [(r[0], int(r[6]), int(r[7]), r[8]) for r in rows("SCENARIOS")
                        if r[0].startswith("chat.")]
            self.assertEqual(proposed, expected)
            self.assertEqual([(i, *ordinary(i[5:])) for i, *_ in expected], expected)


if __name__ == "__main__":
    unittest.main(verbosity=2)
