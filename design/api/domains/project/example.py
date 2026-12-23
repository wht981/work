"""In-memory examples for #44 only. No storage, identity service or dispatch."""
from copy import deepcopy


class Failure(Exception):
    pass


def require(ok, code):
    if not ok:
        raise Failure(code)


class Book:
    """One synthetic profile and actor. Keys are endpoint pairs, never assignment IDs."""

    def __init__(self):
        self.projects = {}
        self.outside = {
            "messages": {"free": ["一句问答"], "design": ["旧消息"], "hub": ["D 和 R 发言"]},
            "receipt": ("run-B", "review", "unknown"),
            "draft": ("design", "再看一下", 4, 1, 72),
            "grants": {"R": ["read-B"], "H": []},
            "sessions": {"review": "s1"}, "memory": {"R": ["private"]},
        }
        self.calls = []  # simulated non-local operations only
        self.access = "valid"
        self.visible = {(kind, key) for kind, names in (
            ("Task", ("38", "9", "13")), ("Bot", ("R", "D")), ("User", ("H",)),
            ("Chat", ("design", "new", "review", "hub", "free"))) for key in names}
        self.writable = self.visible.copy()  # relation editing only
        self.marks, self.revisions, self.results, self.events = {}, {}, {}, []

    def effect(self, operation):
        """Count boundary requests without ever contacting a service."""
        if operation not in ("read", "write"):
            self.calls.append(operation)
            raise Failure("forbidden-effect")
        require(self.access == "valid", "denied")

    def find(self, *, task=None, target=None, mark=None):
        self.effect("read")
        require(task or target, "invalid")
        require(mark in (None, "related", "assigned"), "invalid")
        hits = []
        for key, value in self.marks.items():
            if ("Task", key[0]) not in self.visible or key[1:] not in self.visible:
                continue
            if (task and key[0] != task) or (target and key[1:] != target):
                continue
            require(value in ("related", "assigned"), "unsupported")
            if mark != "assigned" or value == mark:
                hits.append(key)
        return sorted(hits)

    def write(self, *, interrupt=False, **data):
        move = "fromKind" in data
        keys = {"taskId", "requestId"}
        if move:
            keys.update(("fromKind", "fromId", "fromRevision", "toKind", "toId", "toRevision"))
        else:
            keys.update(("targetKind", "targetId", "expectedRevision", "linked"))
            require(type(data.get("linked")) is bool, "invalid")
            if data["linked"]:
                keys.add("mark")
                require(data.get("mark") in ("assigned", "related"), "invalid")
        require(set(data) == keys, "invalid")
        for field, value in data.items():
            if field.endswith("Revision"):
                require(type(value) is int and 0 <= value < 2**53, "invalid")
            elif field != "linked":
                require(isinstance(value, str) and value.strip(), "invalid")

        task, request = data["taskId"], data["requestId"]
        if move:
            old = (task, data["fromKind"], data["fromId"])
            new = (task, data["toKind"], data["toId"])
            require(old != new and (old[1] == "Chat") == (new[1] == "Chat"), "invalid")
            updates = [(old, data["fromRevision"], "related"), (new, data["toRevision"], "assigned")]
        else:
            key = (task, data["targetKind"], data["targetId"])
            updates = [(key, data["expectedRevision"], data.get("mark"))]

        self.effect("write")
        for key, _, _ in updates:
            require(key[1] in ("Chat", "Bot", "User"), "invalid")
            require({("Task", task), key[1:]} <= self.visible & self.writable, "denied")
            require(self.marks.get(key) in (None, "related", "assigned"), "unsupported")
        if request in self.results:
            frozen, result = self.results[request]
            require(frozen == data, "reused")
            return list(result)
        for key, rev, _ in updates:
            require(self.revisions.get(key, 0) == rev, "conflict")
        if move:
            require(self.marks.get(old) == "assigned" and self.marks.get(new) != "assigned", "invalid")

        # Stage both halves and the ledger before publishing. Fault after the first half.
        pending = deepcopy(self)
        result = []
        for key, rev, mark in updates:
            if pending.marks.get(key) != mark:
                rev += 1
                pending.revisions[key] = rev
                event = dict(taskId=task, targetKind=key[1], targetId=key[2],
                             linked=mark is not None, revision=rev, actorId="editor",
                             at="2026-12-23T09:00:00Z", changeId="change-" + request,
                             eventId="e" + str(len(pending.events) + 1))
                if mark is None:
                    del pending.marks[key]
                else:
                    pending.marks[key] = event["mark"] = mark
                pending.events.append(event)
            result.append(rev)
            require(not interrupt, "interrupted")
        pending.results[request] = (data, tuple(result))
        self.__dict__.update(pending.__dict__)
        return result


def add_dependency(graph, task, prerequisite, scope):
    stack, seen = [prerequisite], set()
    while stack:
        node = stack.pop()
        require(node != task, "cycle")
        if node not in seen:
            seen.add(node)
            stack.extend(p for (t, p, _) in graph if t == node)
    graph[task, prerequisite, scope] = True


def allowed_scope(graph, task, scope, completed):
    return all(p in completed for t, p, s in graph if t == task and s == scope)


def advance(task, intent, basis=None):
    """Manual review subset. Evidence arguments stand for verified local facts."""
    phase = task["phase"]
    if intent == "archive":
        task["archived"] = True
    elif intent == "cancel" and phase in ("pending", "active", "review"):
        require(basis, "basis")
        task.update(phase="cancelled", paused=False)
    elif intent == "reopen" and phase in ("cancelled", "completed"):
        task.update(phase="pending", version=None, paused=False)
        task.pop("returned", None)
    elif intent in ("pause", "resume") and phase in ("pending", "active", "review"):
        task["paused"] = intent == "pause"
    elif task["paused"]:
        raise Failure("paused")
    elif intent == "start" and (phase == "pending" or (phase == "review" and task.get("returned"))):
        require(basis == "accepted", "basis")
        task.update(phase="active", version=None)
        task.pop("returned", None)
    elif intent == "submit" and phase == "active":
        require(basis, "basis")
        task.update(phase="review", version=basis)
    elif intent in ("complete", "return") and phase == "review":
        state = "accepted" if intent == "complete" else "returned"
        require(not task.get("returned") and basis == ("38", task["version"], state), "basis")
        if intent == "complete":
            task["phase"] = "completed"
        else:
            task["returned"] = True
    else:
        raise Failure("invalid")


def project_link(project, expected, kind, target, revision, catalog, linked):
    """Authorized local edit. User/Bot participation belongs to 03."""
    require(kind in ("Task", "Chat", "Source"), "invalid")
    key = (kind, target)
    require(key in catalog, "denied")
    actual, state = catalog[key]
    require(project["revision"] == expected and actual == revision, "conflict")
    if linked and kind == "Source":
        require(state == "available", "unavailable")
    if (key in project["links"]) != linked:
        update = project["links"].add if linked else project["links"].remove
        update(key)
        project["revision"] += 1
    return project["revision"]


def preview_project(project, pending):
    return project["revision"], frozenset(project["links"]), frozenset(pending)


def remove_project(projects, key, preview, pending):
    require(preview_project(projects[key], pending) == preview, "conflict")
    require(not pending, "blocked")
    del projects[key]
