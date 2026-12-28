"""Conservative re-run selection. Inputs are repository-relative old AND new names."""
import json
from pathlib import PurePosixPath
import sys

from evidence import CASES

# Include consuming paths, not just the immediate owner's module tests.
GROUPS = {
    (2, 3, 4, 5, 9): ("runtime/process-pool/",),
    (2, 5): ("adapters/codex/",),
    (3, 5): ("adapters/acp/src/kimi_code/", "adapters/acp/tests/kimi_code/"),
    (4, 5): ("adapters/acp/src/opencode/", "adapters/acp/tests/opencode/"),
    (3, 4, 5): ("adapters/acp/src/transport/", "adapters/acp/src/transport.rs",
                "adapters/acp/src/rpc.rs", "adapters/acp/src/permissions.rs",
                "adapters/acp/src/lib.rs", "adapters/acp/src/models.rs",
                "adapters/acp/tests/protocol.rs", "adapters/acp/tests/protocol/"),
    (1, 2, 3, 4, 5, 7, 9, 10): ("core/src/harness/",),
    (1, 2, 3, 4, 5, 9): ("core/src/chat/", "core/src/events/"),
    (1, 2, 3, 4, 5, 6, 7, 9, 10): ("core/src/dispatch/",),
    (5, 6): ("core/src/materials/",),
    (5,): ("core/src/compose/context.rs", "core/src/compose/context/"),
    (7, 8, 10): ("core/src/project/",),
    (8, 10): ("core/src/delivery/", "core/src/coordination/domain/followup.rs",
              "core/src/coordination/domain/followup/"),
    (7, 10): tuple("core/src/coordination/" + path for path in (
        "domain/bots.rs", "domain/bot_state.rs", "domain/bots/", "store/bots.rs",
        "tests/bot_config/", "domain/director.rs", "domain/director/", "domain/proposal.rs",
        "domain/proposal/", "store/directors.rs", "store/proposals.rs", "domain/selection.rs",
        "domain/link.rs", "domain/teams.rs", "domain/returns.rs", "domain/returns/",
        "domain/reconcile.rs", "domain/swarm/", "domain/swarm.rs", "store/links.rs", "store/returns.rs")),
}


def impact(paths):
    cases, fallback = {"T0"}, []
    if not paths:
        fallback.append("empty")
    for name in paths:
        path = PurePosixPath(name)
        if (path.is_absolute() or ".." in path.parts or "\\" in name or name != path.as_posix()
                or path.name in {"Cargo.toml", "Cargo.lock", "build.rs"}):
            fallback.append("invalid-or-build")
            continue
        matches = [group for group, patterns in GROUPS.items()
                   if any(name.startswith(p) if p.endswith("/") else name == p for p in patterns)]
        if len(matches) != 1:
            fallback.append("shared-or-unknown")
            continue
        cases.update(f"T{index}" for index in matches[0])
    return dict(cases=[case for case in CASES if fallback or case in cases],
                full_suite_reasons=sorted(set(fallback)))


if __name__ == "__main__":
    print(json.dumps(impact(sys.argv[1:])))
