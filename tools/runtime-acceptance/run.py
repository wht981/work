"""Offline D2 driver. Only locally compiled probes are executable inputs."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from clients import codex, handoff, kimi, timeouts
from evidence import (BASE, CASES, CLIENTS, FAULTS, PROBES, REQUIRED, WRITER_PROBES,
                      command, evaluate, record, versions)
from impact import impact
from workflows import review, schedule, tool_return, workspace

ROOT = Path(__file__).resolve().parents[2]
SIMULATIONS = {"T2": codex, "T3": kimi, "T4": timeouts, "T5": handoff,
               "T6": workspace, "T7": schedule, "T8": review, "T10": tool_return}


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def revision(candidate):
    head = git("rev-parse", "HEAD")
    if candidate is None:
        candidate = head
    if not re.fullmatch("[0-9a-f]{40}", candidate) or git("cat-file", "-t", candidate) != "commit":
        raise ValueError("candidate must be a full local commit")
    git("merge-base", "--is-ancestor", BASE, candidate)
    git("merge-base", "--is-ancestor", BASE, head)
    return versions(head, candidate)


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def parse_probe(stdout):
    facts = [line.split("D2 ", 1)[1] for line in stdout.splitlines() if "D2 " in line]
    if len(facts) != 1 or len(re.findall(r"^test result: ok\. 1 passed; 0 failed;", stdout, re.M)) != 1:
        raise ValueError("expected exactly one successful probe and one observation")
    return json.loads(facts[0], object_pairs_hook=unique)


def probe(fixed_command):
    with tempfile.TemporaryDirectory(prefix="work-runtime-") as tmp:
        env = dict(os.environ, TMPDIR=tmp, WORK_TEST_ROOT=tmp, WORK_QUIET="1",
                   CI="1", CARGO_NET_OFFLINE="true", BROWSER="none")
        for key in ("WORK_D2_CHILD_CUT", "WORK_PREVIEW", "RUST_TEST_NOCAPTURE"):
            env.pop(key, None)
        proc = subprocess.run(fixed_command.split(), cwd=ROOT, env=env, text=True,
                              stdout=subprocess.PIPE, check=True)
        return parse_probe(proc.stdout)


def collect(selected, version, absent=()):
    rows = []
    for case in selected:
        clients = list(REQUIRED.get(case, ()))
        if set(clients).intersection(absent):
            rows.append(dict(version, case=case, tests=0, command=command(case),
                             clients=[c for c in clients if c not in absent], observed=None, control=None))
            continue
        try:
            facts = probe(command(case)) if case in PROBES else SIMULATIONS[case]()
            writers = {}
            if case == "T9":
                for name, (cmd, _) in WRITER_PROBES.items():
                    try:
                        writers[name] = probe(cmd)
                    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
                        # Keep the other observations. Missing writer facts fail independently.
                        print(f"{case}: {type(exc).__name__} in {cmd}", file=sys.stderr)
            rows.append(record(case, facts, version, **writers))
        except (OSError, ValueError, AssertionError, LookupError, subprocess.CalledProcessError) as exc:
            print(f"{case}: {type(exc).__name__} in {command(case)}", file=sys.stderr)
            # Preserve the remaining paths. The mandatory missing case fails closed.
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    scope = parser.add_mutually_exclusive_group()
    scope.add_argument("--only", choices=CASES, nargs="+")
    scope.add_argument("--changed", nargs="+", metavar="PATH")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--verify", type=Path, metavar="JSON")
    mode.add_argument("--capture", action="store_true", help="print fixture input for replay")
    parser.add_argument("--candidate", help="independently pinned SHA for --verify")
    parser.add_argument("--without", choices=CLIENTS, action="append", default=[])
    parser.add_argument("--inject", choices=CASES, help="substitute a single corrupt observation")
    args = parser.parse_args()
    if args.verify and (args.without or args.inject) or args.candidate and not args.verify:
        parser.error("client removal and injection are local only, --candidate requires --verify")
    selected = impact(args.changed)["cases"] if args.changed else (args.only or list(CASES))
    if len(set(selected)) != len(selected) or (args.inject and args.inject not in selected):
        parser.error("select distinct paths including the injected path")
    version = revision(args.candidate)
    dirty = bool(git("status", "--porcelain", "--untracked-files=normal"))
    if args.verify:
        rows = json.loads(args.verify.read_text(encoding="utf-8"), object_pairs_hook=unique)
    else:
        rows = collect(selected, version, args.without)
        if args.inject:
            for row in rows:
                if row["case"] == args.inject and row["observed"] is not None:
                    key, value = FAULTS[args.inject]
                    row["observed"][key] = value
    report = evaluate(rows, version, selected)
    report["dirty"] = dirty or bool(git("status", "--porcelain", "--untracked-files=normal"))
    if git("rev-parse", "HEAD") != version["head"]:
        raise ValueError("HEAD changed while running")
    if report["dirty"] and (args.capture or args.verify):
        raise ValueError("only a clean commit can export or verify SHA-bound evidence")
    print(json.dumps(rows if args.capture else report, ensure_ascii=False, sort_keys=True, indent=2))
    return int(report["offline"] in ("fail", "untested"))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(json.dumps({"offline": "fail", "invalid_input": type(exc).__name__}))
        sys.exit(2)
