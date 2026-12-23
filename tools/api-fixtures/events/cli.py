"""Command line entry for the #65 event/evidence/receipt fault simulator.

Usage (from the repository root or this directory, Python 3.9+ stdlib only):

    python3 -I -B tools/api-fixtures/events/cli.py --all
    python3 -I -B tools/api-fixtures/events/cli.py --scenario out-of-order-batches
    python3 -I -B tools/api-fixtures/events/cli.py --all --repeat 2
    python3 -I -B tools/api-fixtures/events/cli.py --check
    python3 -I -B tools/api-fixtures/events/cli.py --write-expected
    python3 -I -B tools/api-fixtures/events/cli.py --selftest

All output is deterministic JSON for a fixed seed. No network, clock, file
writes (except --write-expected) or external processes are used.
"""
import argparse
import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from scenarios import DEFAULT_SEED, SCENARIOS, run_scenario

EXPECTED_DIR = Path(__file__).resolve().parent / "expected"


def render_json(payload):
    return json.dumps(payload, ensure_ascii=False, sort_keys=True, indent=2) + "\n"


def scenario_names():
    return sorted(SCENARIOS)


def run_all(seed):
    return {name: run_scenario(name, seed) for name in scenario_names()}


def check_expected(expected_dir=EXPECTED_DIR, seed=DEFAULT_SEED):
    """Replay every scenario and compare with the fixed expected files."""
    mismatches = []
    for name in scenario_names():
        path = Path(expected_dir) / f"{name}.json"
        actual = render_json(run_scenario(name, seed))
        if not path.exists():
            mismatches.append((name, "missing-expected-file"))
        elif path.read_text(encoding="utf-8") != actual:
            mismatches.append((name, "content-mismatch"))
    return mismatches


def write_expected(seed=DEFAULT_SEED):
    for name in scenario_names():
        path = EXPECTED_DIR / f"{name}.json"
        path.write_text(render_json(run_scenario(name, seed)), encoding="utf-8")


def selftest():
    suite = unittest.defaultTestLoader.loadTestsFromName("test_events")
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if result.wasSuccessful() else 1


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--scenario", help="run only this scenario")
    parser.add_argument("--all", action="store_true", help="run every scenario")
    parser.add_argument("--seed", type=int, default=DEFAULT_SEED)
    parser.add_argument("--repeat", type=int, default=1,
                        help="replay each selected scenario N times and verify "
                             "byte-identical output")
    parser.add_argument("--check", action="store_true",
                        help="compare all scenarios against expected/*.json")
    parser.add_argument("--write-expected", action="store_true",
                        help="regenerate expected/*.json (explicit, manual)")
    parser.add_argument("--selftest", action="store_true",
                        help="run the unittest suite including negative tests")
    args = parser.parse_args(argv)

    if args.selftest:
        return selftest()
    if args.write_expected:
        write_expected(args.seed)
        print(f"wrote {len(scenario_names())} expected files to {EXPECTED_DIR}")
        return 0
    if args.check:
        mismatches = check_expected(seed=args.seed)
        for name, reason in mismatches:
            print(f"mismatch {name}: {reason}")
        if mismatches:
            return 1
        print(f"check ok: {len(scenario_names())} scenarios match expected files")
        return 0
    if args.scenario:
        if args.scenario not in SCENARIOS:
            print(f"unknown scenario {args.scenario!r}; known: {', '.join(scenario_names())}",
                  file=sys.stderr)
            return 2
        selected = [args.scenario]
    elif args.all:
        selected = scenario_names()
    else:
        parser.error("choose --scenario NAME, --all, --check, --write-expected or --selftest")

    outputs = {}
    for name in selected:
        runs = [render_json(run_scenario(name, args.seed)) for _ in range(max(1, args.repeat))]
        if len(set(runs)) != 1:
            print(f"non-deterministic output for {name}", file=sys.stderr)
            return 1
        outputs[name] = json.loads(runs[0])
    payload = outputs[selected[0]] if args.scenario else outputs
    sys.stdout.write(render_json(payload))
    return 0 if all(out["result"] == "pass" for out in outputs.values()) else 1


if __name__ == "__main__":
    sys.exit(main())
