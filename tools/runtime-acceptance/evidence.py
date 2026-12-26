"""Independent oracle for the D2 offline fixture. Never execute an evidence field."""
BASE = "600d0daead676b0f400b67efc5abeeef046d233b"
CLIENTS = ("codex", "kimi", "opencode")
REQUIRED = {"T2": CLIENTS[:1], "T3": CLIENTS[1:2], "T4": CLIENTS[2:], "T5": CLIENTS}
PROBES = {"T0": "manual_reopen", "T1": "message_replay", "T9": "crash_recovery"}
CARGO = "sh app/cargo.sh test --locked --offline -p records --test runtime_matrix"
WRITER = {"ledger.held": 1, "legacy.busy": 1, "wire.sends": 0}
WRITER_COMMAND = f"{CARGO} pending_writer_observation -- --exact --nocapture"
CHAT_WRITER = {
    f"{key}.{terminal}.{field}": expected
    for key in ("thread", "route_id")
    for terminal in ("succeeded", "failed", "interrupted")
    for field, expected in {"locked": 1, "attempts": 0, "reservations": 0, "runs": 0,
                            "acquires": 0, "starts": 0, "sends": 0, "released": 1, "other_account": 1}.items()
}
WRITER_PROBES = {
    "writer": (WRITER_COMMAND, WRITER),
    "chat_writer": (f"{CARGO} pending_chat_writer_observation -- --exact --nocapture", CHAT_WRITER),
}
DRIVER = "python3 -B tools/runtime-acceptance/run.py"

# Counts are qualified by their observation point. Strings are exact fixture facts.
CASES = {
    "T0": {"pool.starts": 0, "wire.sends": 0, "core.denials": 2,
           "reopen.decision": "defer", "reopen.draft": 1, "control.sends": 1},
    "T1": {"ledger.spends": 1, "ledger.runs": 1, "ledger.links": 1, "wire.sends": 1,
           "reopen.messages": 1, "reopen.state": "succeeded", "wire.replays": 0},
    "T2": {"wire.handshake": "initialize/initialized", "wire.answer_thread": "A",
           "wire.answer_id": 7, "wire.answers": 1, "wire.interrupt": "B",
           "wire.stops": 1, "wire.stale": 0, "wire.read": 1, "wire.resume": 0,
           "wire.resends": 0, "wire.other": 0, "ack.terminal": 0, "session.B": "interrupted"},
    "T3": {"kimi.final": 2, "kimi.A.end": 1, "kimi.B.end": 0, "kimi.A.chunks": 1, "kimi.B.chunks": 1,
           "wire.denials": 1, "wire.other": 0, "wire.resends": 0},
    "T4": {"wire.sends": 1, "wire.resends": 0, "clock.seconds": 85,
           "clock.before": "pending", "clock.budget": 30, "clock.long_budget": "pending",
           "session.last": "Submitted",
           "session.stage": "await_first_frame", "session.state": "unknown",
           "session.foreign_receipts": 0},
    "T5": {"route.misattributed": 0, "wire.cross_answers": 0, "wire.disclosures": 0,
           "wire.new": 0, "route.stale": 0, "codex.owner": "codex", "kimi.owner": "kimi",
           "opencode.owner": "opencode", "route.same_ids": 3, "manifest.before": 1, "route.own_answers": 3},
    "T6": {"workspace.stale_writes": 0, "workspace.creates": 1, "workspace.other": 0,
           "workspace.rebound_creates": 0, "reopen.rebound_matches": 0, "reopen.object": "only.txt@B"},
    "T7": {"proposal.read_actions": 0, "scheduler.unconfirmed": 0, "scheduler.peak": 2, "scheduler.duplicate": 0,
           "scheduler.E": 1, "scheduler.retained": 1, "scheduler.revoked": 1,
           "scheduler.D_ready": 0, "scheduler.B": "unknown", "scheduler.C": "done"},
    "T8": {"review.window": 0, "review.cross_set": 0, "review.self": 0, "review.human": 0,
           "review.retested": "B", "review.history": 1, "review.independent": 1},
    "T9": {"ledger.orphans": 0, "ledger.runs": 5, "wire.registered": 0, "wire.before": 0, "wire.partial": 1,
           "wire.eof": 1, "wire.exit": 1, "wire.replays": 0, "reopen.before": "not_sent",
           "reopen.registered": "unknown", "reopen.partial": "unknown", "reopen.eof": "unknown", "reopen.exit": "unknown",
           "ledger.wrong_changes": 0},
    "T10": {"proposal.invalid": 0, "wire.waiting": 1, "wire.ended": 0, "wire.stale": 0, "lookup.returns": 0,
            "lookup.reads": 2, "wire.target": "original"},
}

# Deliberately corrupt one fact, leaving all other facts intact.
FAULTS = {
    "T0": ("pool.starts", 1), "T1": ("ledger.spends", 2),
    "T2": ("wire.answer_thread", "B"), "T3": ("kimi.B.end", 1),
    "T4": ("wire.resends", 1), "T5": ("kimi.owner", "codex"),
    "T6": ("workspace.stale_writes", 1), "T7": ("scheduler.D_ready", 1),
    "T8": ("review.cross_set", 1), "T9": ("wire.replays", 1),
    "T10": ("wire.ended", 1),
}


def versions(head, candidate):
    return dict(base=BASE, head=head, candidate=candidate, interface="d2-offline/1", mode="fixture")


def command(case):
    if case in PROBES:
        return f"{CARGO} {PROBES[case]} -- --exact --nocapture"
    return f"{DRIVER} --only {case}"


def record(case, facts, version, writer=None, chat_writer=None):
    field, bad = FAULTS[case]
    row = dict(version, case=case, tests=1, clients=list(REQUIRED.get(case, ())),
               command=command(case), observed=facts, control={**facts, field: bad})
    if case == "T9":
        row.update(writer=writer, chat_writer=chat_writer)
        for name, (cmd, _) in WRITER_PROBES.items():
            row[f"{name}_command"] = cmd
    return row


def differences(expected, actual):
    if type(actual) is not dict:
        return ["observations"]
    errors = [key for key, value in expected.items()
              if type(actual.get(key)) is not type(value) or actual[key] != value]
    if actual.keys() - expected.keys():
        errors.append("unknown observation")
    return errors


def check(case, row, version):
    meta = dict(version, case=case, tests=1, command=command(case))
    excluded = {"observed", "control", "clients"}
    if case == "T9":
        for name, (cmd, _) in WRITER_PROBES.items():
            meta[f"{name}_command"] = cmd
            excluded.add(name)
    errors = differences(meta, {k: v for k, v in row.items() if k not in excluded})
    required = set(REQUIRED.get(case, ()))
    clients = row.get("clients")
    if (type(clients) is not list or not all(isinstance(c, str) for c in clients)
            or len(set(clients)) != len(clients) or set(clients) - required):
        return ["clients", *errors], []
    missing = sorted(required - set(clients))
    if missing and row.get("observed") is None and row.get("control") is None:
        if row.get("tests") == 0 and type(row["tests"]) is int:
            errors.remove("tests")
        return errors, missing
    expected = CASES[case]
    errors.extend(differences(expected, row.get("observed")))
    field, bad = FAULTS[case]
    control = row.get("control")
    if (differences(expected, control) != [field]
            or differences({**expected, field: bad}, control)):
        errors.append("control")
    return errors, missing


def evaluate(rows, version, selected=None):
    wanted = set(CASES if selected is None else selected)
    by_case = {}
    invalid = not wanted or not wanted.issubset(CASES) or type(rows) is not list
    for row in rows if type(rows) is list else ():
        case = row.get("case") if type(row) is dict else None
        if not isinstance(case, str) or case not in wanted:
            invalid = True
        else:
            by_case.setdefault(case, []).append(row)
    paths = {}
    for case in CASES:
        if case not in wanted:
            paths[case] = dict(verdict="not_applicable")
            continue
        entries = by_case.get(case, [])
        missing = []
        if len(entries) != 1:
            errors = ["duplicate" if entries else "missing"]
        else:
            errors, missing = check(case, entries[0], version)
        verdict = "fail" if errors else "untested" if missing else "pass"
        result = dict(verdict=verdict, errors=errors, missing_clients=missing, command=command(case))
        result["coverage"] = "rust_core" if case in PROBES else "python_simulation"
        if verdict == "pass":
            result.update(facts=entries[0]["observed"], tests=1, assertions=len(CASES[case]),
                          rejected_control=FAULTS[case][0])
        if case == "T9" and len(entries) == 1:
            result["recovery"] = verdict
            for name, (cmd, expected) in WRITER_PROBES.items():
                observed = entries[0].get(name)
                problems = differences(expected, observed)
                result[name] = dict(command=cmd, expected=expected, assertions=len(expected),
                                    verdict="fail" if problems else "pass", errors=problems)
                if type(observed) is dict and all(type(observed.get(k)) is int for k in expected):
                    result[name]["observed"] = {k: observed[k] for k in expected}
                if problems:
                    result["verdict"] = "fail"
                    result["errors"].append(f"pending_{name}")
        paths[case] = result
    states = {path["verdict"] for path in paths.values()}
    offline = ("fail" if invalid or "fail" in states else "untested" if "untested" in states
               else "partial" if "not_applicable" in states else "pass")
    summary = {state: sum(path["verdict"] == state for path in paths.values())
               for state in ("pass", "fail", "untested", "not_applicable")}
    return dict(version, offline=offline, invalid_suite=invalid, summary=summary, paths=paths,
                unverified=dict.fromkeys(("composition", "binary", "account", "review", "human"), "untested"))
