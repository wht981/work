"""Run the 36 offline checks on one product commit or rehearse with pinned sources."""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile

import run

OLD_SUITE = "a19c2f3ab80a16987d5470b3b6660d4dbbbae7f1"
OLD_H6 = "d5be294bfa028ba2263c13f540f31738e5d7773f"
HEADS = {
    "H1": "a85de89a16938d12b9ccfa1f6f08d816db1719f1",
    "H2": "054ffac7926aa7804bbd561dde66889c99e5633f",
    "H3": "0d6d5f2655e200e1345183196bf72d0944323231",
    "H4": "0e2f17fbbc149f9d3c186adea893809a2423884f",
    "H5": "2678a7b57a45e29de6525115c64a616f31516ecc",
    "H6": "371c4cc1c0a9eb018f1f155a6df1f0f8f9374ca1",
    "H7": "940d55138585b9839d1b6c602fa11d34d0fa8a5e",
}
POLL = ("h6_previous_database", "h6_before_first_poll", "h6_before_first_poll_reopened")
ADAPTERS = {
    "mock-codex": ("codex_owner", ("h1_nested_owner",)),
    "mock-acp": ("acp_origin", ("h2_initialize_handoff", "h3_legacy_is_not_strict")),
}


# Only these files belong to the pinned rehearsal. The complete H6 archive
# is its base. Never derive this list from a branch diff against main.
SOURCES = {
    "H1": ("native.rs", "native/history.rs", "native/history/content.rs"),
    "H2": ("opencode/README.md", "opencode/handshake.rs", "opencode/mod.rs"),
    "H3": ("kimi_code/README.md", "kimi_code/mod.rs", "kimi_code/negotiation.rs"),
    "H4": ("harness/discovery.rs", "harness/discovery/locations.rs",
           "harness/tests/discovery.rs", "harness/tests/discovery/locations.rs"),
    "H5": ("harness/catalog.rs", "harness/refresh.rs", "harness/tests/catalog.rs",
           "harness/tests/catalog/evidence.rs", "harness/tests/refresh.rs",
           "harness/tests/refresh/validity.rs"),
    "H7": ("pipes.rs", "pool/acquire.rs", "pool/duplex.rs"),
}


def overlay(root, heads):
    seen = set()
    for line, files in SOURCES.items():
        sha = heads[line]
        run.git("merge-base", "--is-ancestor", run.BASE, sha)
        prefix = run.PACKAGES[run.CASES[line][0]] + "/src/"
        paths = [prefix + name for name in files]
        if run.git("diff", "--name-only", run.BASE, heads["H6"], "--", *paths):
            raise ValueError(f"{line}: would overwrite changes in the rehearsal base")
        for name in paths:
            if (name in seen or ".." in Path(name).parts
                    or not run.git("ls-tree", sha, "--", name).startswith("100644 blob ")):
                raise ValueError(f"{line}: unexpected or overlapping source")
            seen.add(name)
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(subprocess.check_output(["git", "show", sha + ":" + name], cwd=run.ROOT))


def append(root, suite, package, name):
    target = root / run.PACKAGES[package] / "tests/harness_journey.rs"
    with target.open("a", encoding="utf-8") as dest:
        print(run.git("show", f"{suite}:{run.HERE}/{name}.rs"), file=dest)


def check(root, package, names):
    with run.isolated() as env:
        env.update(CARGO_BUILD_JOBS="1", CARGO_NET_OFFLINE="true",
                   CARGO_TARGET_DIR=str(root / "target"), H8_DATABASE=str(root.parent))
        env.pop("RUST_TEST_NOCAPTURE", None)
        proc = subprocess.run(run.test_command(package, names), cwd=root, env=env,
                              text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if proc.returncode:
        print(proc.stdout, proc.stderr[-2400:], file=sys.stderr)
    return run.parse_tests(package, names, proc.stdout, proc.returncode)


def sample(root, suite, heads, combined, *, candidate=None):
    root.mkdir()
    lines = list(run.CASES) if combined else ["H6"]
    product = heads["H6"] if candidate is None else candidate
    run.export(root, product, suite, lines)
    if combined:
        if candidate is None:
            overlay(root, heads)
        for package, (name, _) in ADAPTERS.items():
            append(root, suite, package, name)
    append(root, suite, "records", "reopen")
    results = {}
    for line in lines:
        results[line] = check(root, run.CASES[line][0], run.names_for(line, product))
    if combined:
        for package, (_, names) in ADAPTERS.items():
            results[package] = check(root, package, names)
    results["first_poll"] = check(root, "records", POLL)
    return summarize(results, 36 if combined else 7)


def summarize(results, expected):
    rows = [(name, state) for cases in results.values() for name, state in cases.items()]
    states = [state for _, state in rows]
    if len(rows) != expected or len(dict(rows)) != expected or set(states) - {"ok", "FAILED"}:
        raise ValueError("missing or unexpected cross-version results")
    failed = states.count("FAILED")
    return dict(tests=len(states), failed=failed, results=results,
                offline="pass" if states and not failed else "fail")


def client_matrix(suite, product, results):
    controls = {line: results[line] for line in run.CASES}
    clients = run.report(suite, product, controls)["clients"]
    owner = results["mock-codex"]["h1_nested_owner"]
    clients["Codex"]["content_ownership"] = "pass" if owner == "ok" else "fail"
    for client, case in (("OpenCode", "h2_initialize_handoff"), ("Kimi Code", "h3_legacy_is_not_strict")):
        if results["mock-acp"][case] != "ok":
            clients[client]["handshake"] = "fail"
    return clients


def replay(root, suite, *, candidate=None, historical=False):
    direct = candidate is not None
    if direct and (historical or candidate == run.BASE):
        raise ValueError("use run.py for the original baseline, or --historical for the old H6")
    # A direct run needs no local feature refs or unsquashed tester commits.
    fixture = suite if direct else OLD_SUITE
    old = root / "old"
    old.mkdir(parents=True)
    run.export(old, run.BASE, fixture, [])
    append(old, suite, "records", "seed")
    seed = check(old, "records", ("h6_build_old_database",))
    if seed != {"h6_build_old_database": "ok"}:
        raise ValueError("failed to build a verified original database")
    report = dict(baseline=run.BASE, original_fixture=fixture, seed=seed, suite=suite,
                  source="synthetic", real="untested")
    if direct:
        report.update(mode="commit", candidate=candidate)
        combined = sample(root / "combined", suite, None, True, candidate=candidate)
        passed = combined["offline"] == "pass"
    else:
        heads = dict(HEADS)
        if historical:
            heads["H6"] = OLD_H6
        single = sample(root / "single", suite, heads, False)
        combined = sample(root / "combined", suite, heads, True)
        report.update(mode="historical" if historical else "rehearsal", products=heads, single=single)
        passed = single["offline"] == combined["offline"] == "pass"
    report["clients"] = client_matrix(suite, candidate if direct else heads["H6"], combined["results"])
    return dict(report, combined=combined, offline="pass" if passed else "fail")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--sha", help="run all 36 cases on this exact full product SHA without overlays")
    mode.add_argument("--historical", action="store_true", help="reproduce the d5be294 failures")
    parser.add_argument("--verify", type=Path, help="compare with a fresh replay")
    args = parser.parse_args()
    suite = run.clean_head()
    with tempfile.TemporaryDirectory(prefix="h8-upgrade-") as tmp:
        report = replay(Path(tmp), suite, candidate=args.sha, historical=args.historical)
    if run.clean_head() != suite:
        raise ValueError("tester changed during run")
    if args.verify:
        run.compare(report, args.verify.read_text(encoding="utf-8"))
    print(run.encode(report))
    return int(report["offline"] != "pass")


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(f"H8 invalid: {error}", file=sys.stderr)
        sys.exit(2)
