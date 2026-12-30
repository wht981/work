"""Replay H6 migration separately and alongside the pinned H1–H7 source snapshots."""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile

import run

OLD_SUITE = "a19c2f3ab80a16987d5470b3b6660d4dbbbae7f1"
HEADS = {
    "H1": "a85de89a16938d12b9ccfa1f6f08d816db1719f1",
    "H2": "054ffac7926aa7804bbd561dde66889c99e5633f",
    "H3": "0d6d5f2655e200e1345183196bf72d0944323231",
    "H4": "0e2f17fbbc149f9d3c186adea893809a2423884f",
    "H5": "2678a7b57a45e29de6525115c64a616f31516ecc",
    "H6": "d5be294bfa028ba2263c13f540f31738e5d7773f",
    "H7": "940d55138585b9839d1b6c602fa11d34d0fa8a5e",
}
POLL = ("h6_previous_database", "h6_before_first_poll", "h6_before_first_poll_reopened")
ADAPTERS = {
    "mock-codex": ("codex_owner", ("h1_nested_owner",)),
    "mock-acp": ("acp_origin", ("h2_initialize_handoff", "h3_legacy_is_not_strict")),
}


def overlay(root, heads):
    # These seven patches have disjoint production files. Use the
    # original manifests and build tools. Never merge refs or copy other tests.
    seen = set()
    for line, sha in heads.items():
        run.git("merge-base", "--is-ancestor", run.BASE, sha)
        package = run.CASES[line][0]
        prefix = run.PACKAGES[package] + "/src/"
        changes = run.git("diff", "--name-only", run.BASE, sha, "--", prefix)
        if not changes:
            raise ValueError(f"{line}: missing product change")
        for name in changes.splitlines():
            if (name in seen or not name.startswith(prefix) or ".." in Path(name).parts
                    or not name.endswith((".rs", ".md"))
                    or not run.git("ls-tree", sha, "--", name).startswith("100644 blob ")):
                raise ValueError(f"{line}: unexpected or overlapping source")
            seen.add(name)
            if line != "H6":  # H6 is already exported from this exact SHA.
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
        print(proc.stdout or proc.stderr[-2400:], file=sys.stderr)
    return run.parse_tests(package, names, proc.stdout, proc.returncode)


def sample(root, suite, heads, combined):
    root.mkdir()
    lines = list(run.CASES) if combined else ["H6"]
    run.export(root, heads["H6"], suite, lines)
    if combined:
        overlay(root, heads)
        for package, (name, _) in ADAPTERS.items():
            append(root, suite, package, name)
    append(root, suite, "records", "reopen")
    results = {}
    for line in lines:
        results[line] = check(root, run.CASES[line][0], run.names_for(line, heads["H6"]))
    if combined:
        for package, (_, names) in ADAPTERS.items():
            results[package] = check(root, package, names)
    results["first_poll"] = check(root, "records", POLL)
    return summarize(results, 36 if combined else 7)


def summarize(results, expected):
    states = [state for cases in results.values() for state in cases.values()]
    if len(states) != expected or set(states) - {"ok", "FAILED"}:
        raise ValueError("missing or unexpected cross-version results")
    failed = states.count("FAILED")
    return dict(tests=len(states), failed=failed, results=results,
                offline="pass" if states and not failed else "fail")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", type=Path, help="compare with a fresh replay")
    args = parser.parse_args()
    suite = run.clean_head()
    with tempfile.TemporaryDirectory(prefix="h8-upgrade-") as tmp:
        root = Path(tmp)
        old = root / "old"
        old.mkdir()
        run.export(old, run.BASE, OLD_SUITE, [])
        append(old, suite, "records", "seed")
        seed = check(old, "records", ("h6_build_old_database",))
        if seed["h6_build_old_database"] != "ok":
            raise ValueError("failed to build a verified original database")
        single = sample(root / "single", suite, HEADS, False)
        combined = sample(root / "combined", suite, HEADS, True)
    if run.clean_head() != suite:
        raise ValueError("tester changed during run")
    passed = single["offline"] == combined["offline"] == "pass"
    report = dict(baseline=run.BASE, original_fixture=OLD_SUITE, seed=seed, suite=suite,
                  source="synthetic", real="untested", products=HEADS, single=single,
                  combined=combined, offline="pass" if passed else "fail")
    if args.verify:
        run.compare(report, args.verify.read_text(encoding="utf-8"))
    print(run.encode(report))
    return int(not passed)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(f"H8 invalid: {error}", file=sys.stderr)
        sys.exit(2)
