"""内存中的合成证据与调用记录。无系统路径、进程、网络和运行时类型。"""
from copy import deepcopy
from dataclasses import dataclass
from typing import Optional, Tuple


@dataclass(frozen=True)
class Location:
    host: str = "host"
    root: str = "chosen-root"
    directory: str = "dir2"
    scope: str = "drafts"
    repo: Optional[str] = "repo"
    tree: Optional[str] = "W2"
    head: Optional[str] = "tip"
    branch: Optional[str] = "design"
    content: str = "C"
    generation: int = 1


@dataclass(frozen=True)
class Tree:
    identity: str = "W2"
    manager: str = "work"
    revision: int = 1
    risks: Tuple[str, ...] = ()


@dataclass(frozen=True)
class Plan:
    action: str
    target: str
    snapshot: Tree
    expires: int = 5
    grant_revision: int = 1


class Desk:
    def __init__(self):
        self.scene = dict(draft="写到一半", selection=(0, 3, "backward"),
                          focus="editor", location="L2", version="C")
        self.primary = Location()
        self.locations = {"L1": ("前端", Location(directory="dir1", tree="main", branch="main")),
                          "L2": ("前端", self.primary)}
        self.version, self.revision = "C", 1
        self.cache = {"C": "甲😀乙"}
        self.reference = None
        self.revoked = False
        self.events, self.calls = [], []
        self.seen, self.attempts, self.returns = {}, {}, {}
        self.reference_revision = 0
        self.kept = {"branch", "chat", "task", "W2"}

    def choose(self, candidate):
        if candidate in self.locations:
            return candidate
        matches = [key for key, (name, _) in self.locations.items() if candidate == name]
        return matches[0] if len(matches) == 1 else "clarify"

    def check_location(self, observed, *, expected=None, git=True, linked=True, contained=True,
                       reachable=True, writer_free=True, current_grant=True, extra_read=True,
                       known_protocol=True):
        expected = expected or self.primary
        if self.revoked or not all((current_grant, extra_read, linked, contained)):
            return "denied"
        if expected == self.primary and self.scene["location"] not in self.locations:
            return "denied"
        if not known_protocol or (expected.tree and not git):
            return "unsupported"
        if not reachable:
            return "unavailable"
        if observed != expected:
            return "stale"
        return "ready" if writer_free else "busy"

    def view(self, event):
        """消费合成的其他领域通知。仅刷新允许展示的现场，不接受操作指令。"""
        if event == "unlink":
            self.locations.pop(self.scene["location"], None)
        return self.restore()

    def restore(self):
        if self.revoked or self.scene["location"] not in self.locations:
            return "unavailable"
        return "original" if self.scene["version"] == self.version else "relocate"

    def pick(self, start, end):
        if self.revoked:
            return "revoked"
        if self.version not in self.cache:
            return "missing"
        data = self.cache[self.version].encode("utf-16-le")
        if type(start) is not int or type(end) is not int or not 0 <= start < end <= len(data) // 2:
            return "range"
        try:
            data[2 * start:2 * end].decode("utf-16-le")
        except UnicodeDecodeError:
            return "range"
        self.reference_revision += 1
        self.reference = (self.version, start, end, self.reference_revision)
        self.events.append("selected")
        return self.preview()

    def preview(self):
        if self.revoked:
            return "revoked"
        if not self.reference:
            return "missing"
        version, start, end, _ = self.reference
        if self.version != version:
            return "stale"
        return self.cache[version].encode("utf-16-le")[2 * start:2 * end].decode("utf-16-le")

    def drop(self, expected):
        if not self.reference or expected != self.reference_revision:
            return "conflict"
        self.reference = None
        self.reference_revision += 1
        self.events.append("removed")
        return "removed"

    def revoke(self):
        if not self.revoked:
            self.revoked = True
            self.cache.clear()
            self.events.append("revoked")

    def read_external(self, grant=True, interrupt=None):
        if self.revoked:
            return "revoked"
        if self.scene["location"] not in self.locations:
            return "unavailable"
        if not grant:
            return "denied"
        if not self.reference:
            return "missing"
        frozen = self.reference
        requested = frozen[0]
        if requested != self.version:
            return "stale"
        self.calls.append(("read", "L2", requested))
        if interrupt:
            interrupt()
        if self.revoked:
            return "revoked"
        if self.scene["location"] not in self.locations:
            return "unavailable"
        return requested if self.version == requested and self.reference == frozen else "stale"

    def observe(self, event, revision, version):
        if self.revoked:
            return "revoked"
        if event in self.seen:
            return "duplicate" if self.seen[event] == (revision, version) else "conflict"
        if revision > self.revision + 1:
            return "resync"
        if revision == self.revision and version != self.version:
            return "conflict"
        self.seen[event] = revision, version
        if revision <= self.revision:
            return "historical"
        self.revision, self.version = revision, version
        self.events.append("updated")
        return "updated"

    @staticmethod
    def plan(action="remove", tree=Tree()):
        return Plan(action, "new-slot" if action == "create" else tree.identity, tree)

    def submit(self, key, plan, *, tree=Tree(), now=1, grant_revision=1,
               execute=True, confirm=True, outcome="verified"):
        if self.revoked or not execute or self.scene["location"] not in self.locations:
            return "denied"
        if key in self.attempts:
            old, result = self.attempts[key]
            return result if old == plan else "conflict"
        if any(p.target == plan.target and state in ("unknown", "partial")
               for p, state in self.attempts.values()):
            return "reconcile"
        if not confirm:
            return "approval"
        if now >= plan.expires:
            return "expired"
        if plan != self.plan(plan.action, tree) or grant_revision != plan.grant_revision:
            return "stale"
        if tree.risks or plan.action not in ("create", "remove"):
            return "blocked"
        if plan.action == "remove" and (tree.manager != "work" or tree.identity != self.primary.tree
                                        or tree.identity not in self.kept):
            return "blocked"
        if plan.action == "create" and plan.target in self.kept:
            return "blocked"
        self.attempts[key] = (plan, "unknown")
        self.calls.append((plan.action, plan.target))
        if outcome == "verified":
            if plan.action == "remove":
                self.kept.remove(plan.target)
            else:
                self.kept.add(plan.target)
        self.attempts[key] = (plan, outcome)
        return outcome

    def reopen(self):
        return deepcopy(self)

    def reconcile(self, key, *, grant=True, identity="W2", directory=True, registered=True):
        if self.revoked or not grant or self.scene["location"] not in self.locations:
            return "denied"
        plan, result = self.attempts[key]
        if result not in ("unknown", "partial"):
            return result
        self.calls.append(("query", key))
        if identity != plan.target:
            return "unknown"
        if directory != registered:
            result = "partial"
        elif directory == (plan.action == "create"):
            result = "verified"
            if directory:
                self.kept.add(identity)
            else:
                self.kept.discard(identity)
        self.attempts[key] = plan, result
        return result


class ReturnChannel:
    """B2 已交 C 版复核，B1 的原工具等待同一份获准引用。"""

    def __init__(self, desk, call="B1/tool"):
        self.desk = desk
        self.runs = ["B1", "B2"]
        self.call = call
        self.frozen = desk.reference

    def deliver(self, *, disclose=True, waiting=True, lost=False):
        if self.desk.revoked:
            return "revoked"
        if not disclose:
            return "denied"
        if self.call in self.desk.returns:
            original, result = self.desk.returns[self.call]
            return result if original == self.frozen else "conflict"
        if not waiting or not self.frozen or self.desk.reference != self.frozen:
            return "local"
        if self.desk.restore() == "unavailable":
            return "unavailable"
        if self.desk.version != self.frozen[0]:
            return "stale"
        self.desk.returns[self.call] = (self.frozen, "unknown")
        self.desk.calls.append(("disclose", self.call, self.frozen[0], self.desk.preview()))
        if not lost:
            self.desk.returns[self.call] = (self.frozen, "returned")
        return self.desk.returns[self.call][1]

    def replay_rule(self):
        if self.call not in self.desk.returns:
            return "local"
        result = self.deliver()
        return "reconcile" if result == "unknown" else result
