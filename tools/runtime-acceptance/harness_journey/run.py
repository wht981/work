"""H8 independent offline probes. Only run trusted, reviewed local commits."""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
HERE = Path(__file__).resolve().parent.relative_to(ROOT)
sys.path.insert(0, str(ROOT / "tools/git_guard"))
from quiet import isolated

BASE = "73876a8ffb295c1d5d2f44232718261c0058afff"
CLIENTS = {"Codex": ("H1", "codex"), "OpenCode": ("H2", "opencode"), "Kimi Code": ("H3", "kimi")}
PACKAGES = {"mock-codex": "adapters/codex", "mock-acp": "adapters/acp",
            "mock-pool": "runtime/process-pool", "records": "core"}


def pair(prefix):
    return (prefix + "_normal", prefix + "_reject")


CASES = {
    "H1": ("mock-codex", pair("h1")),
    "H2": ("mock-acp", pair("h2")),
    "H3": ("mock-acp", pair("h3")),
    "H4": ("records", pair("catalog::h4")),
    "H5": ("records", pair("catalog::h5")),
    "H6": ("records", ("windows::h6_normal", "windows::h6_delivery_reject", "h6_regrant_reject")),
    "H7": ("mock-pool", pair("h7")),
    "H8": ("records", tuple(n for _, name in CLIENTS.values() for n in pair("switch::" + name))
           + ("switch::cross_client_late_event",)),
}


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def clean_head():
    if git("status", "--porcelain", "--untracked-files=normal"):
        raise ValueError("suite requires a clean commit")
    return git("rev-parse", "HEAD")


def export(root, candidate, suite):
    if not re.fullmatch("[0-9a-f]{40}", candidate) or git("cat-file", "-t", candidate) != "commit":
        raise ValueError("expected full local commit")
    git("merge-base", "--is-ancestor", BASE, candidate)
    sources = ("Cargo.toml", "Cargo.lock", "app", "core", "adapters", "contracts", "runtime")
    frozen = ("*.toml", "*.lock", "*/build.rs", ".cargo", "app/cargo.sh",
              "core/tests/conversation_journey", "core/tests/continuity_journey/environment.rs")
    if git("diff", "--name-only", BASE, candidate, "--", *frozen):
        raise ValueError("build inputs or shared recording fixtures changed")
    tree = git("ls-tree", "-r", candidate, "--", *sources)
    if any(not line.startswith(("100644 blob ", "100755 blob ")) for line in tree.splitlines()):
        raise ValueError("unexpected source entry")
    archive = root / "source.tar"
    git("archive", "--format=tar", "-o", str(archive), candidate, "--", *sources)
    subprocess.run(["tar", "-xf", archive, "-C", root], check=True)
    # Test sources always come from the tester SHA, even if the candidate
    # happens to contain an older H8 suite.
    for directory in PACKAGES.values():
        entry = Path(directory) / "tests/harness_journey.rs"
        paths = [entry]
        if directory == "core":
            paths.extend(entry.parent / "harness_journey" / (name + ".rs")
                         for name in ("catalog", "windows", "switch"))
        for path in paths:
            (root / path).parent.mkdir(parents=True, exist_ok=True)
            (root / path).write_text(git("show", f"{suite}:{path}") + "\n", encoding="utf-8")
    with (root / "core/tests/harness_journey.rs").open("a", encoding="utf-8") as target:
        target.write(git("show", f"{suite}:{HERE}/poll.rs") + "\n")


def command(line):
    package, names = CASES[line]
    return ["sh", "app/cargo.sh", "test", "--locked", "--offline", "-j", "1", "-p", package,
            "--test", "harness_journey", "--", "--format", "pretty", "--test-threads=1",
            "--exact", *names]


def parse(line, stdout, code):
    names = CASES[line][1]
    results = re.findall(r"^test ([\w:]+) \.\.\. (ok|FAILED)$", stdout, re.M)
    failed = sum(state == "FAILED" for _, state in results)
    summary = re.findall(r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; "
                         r"0 ignored; 0 measured; \d+ filtered out; finished in [0-9.]+s$", stdout, re.M)
    if (Counter(n for n, _ in results) != Counter(names)
            or re.findall(r"^running (\d+) tests?$", stdout, re.M) != [str(len(names))]
            or len(re.findall(r"^test result:", stdout, re.M)) != 1
            or summary != [("FAILED" if failed else "ok", str(len(names)-failed), str(failed))]
            or code != (101 if failed else 0)):
        raise ValueError(f"{line}: unexpected test names, count, summary or exit")
    return dict(results)


def report(suite, candidate, results):
    def status(line, subset=None):
        if line not in results:
            return "untested"
        return "pass" if all(results[line][n] == "ok" for n in subset or CASES[line][1]) else "fail"

    clients = {}
    for client, (line, name) in CLIENTS.items():
        clients[client] = dict(discovery=status("H4"), handshake=status(line), catalog=status("H5"),
                               execution=status("H8", pair("switch::" + name)), real="untested")
    packages = {line: dict(package=CASES[line][0], command=command(line), tests=len(rows),
                           status=status(line), cases=rows) for line, rows in results.items()}
    return dict(baseline=BASE, candidate=candidate, suite=suite, clients=clients,
                scope="combined" if set(results) == set(CASES) else "partial",
                source="synthetic", packages=packages, tests=sum(map(len, results.values())),
                offline="pass" if results and all(status(k) == "pass" for k in results) else "fail")


def encode(data):
    return json.dumps(data, sort_keys=True, ensure_ascii=False, allow_nan=False, indent=2)


def unique(items):
    obj = dict(items)
    if len(items) != len(obj):
        raise ValueError("duplicate key")
    return obj


def compare(expected, text):
    if encode(expected) != encode(json.loads(text, object_pairs_hook=unique)):
        raise ValueError("evidence differs from fresh run")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sha", required=True, help="one trusted local product commit")
    parser.add_argument("--only", choices=CASES, nargs="+", default=list(CASES))
    parser.add_argument("--verify", type=Path, help="rerun and compare all fields, including SHAs")
    args = parser.parse_args()
    if len(args.only) != len(set(args.only)):
        parser.error("duplicate line")
    suite = clean_head()
    results = {}
    with tempfile.TemporaryDirectory(prefix="h8-") as tmp:
        root = Path(tmp)
        export(root, args.sha, suite)
        for line in args.only:
            with isolated() as env:
                env.update(CARGO_BUILD_JOBS="1", CARGO_NET_OFFLINE="true", CARGO_TARGET_DIR=str(root / "target"))
                env.pop("RUST_TEST_NOCAPTURE", None)
                proc = subprocess.run(command(line), cwd=root, env=env, text=True,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                if proc.returncode:
                    print(proc.stdout, file=sys.stderr)
                    print(proc.stderr[-1800:], file=sys.stderr)
                results[line] = parse(line, proc.stdout, proc.returncode)
    if clean_head() != suite:
        raise ValueError("tester changed during run")
    evidence = report(suite, args.sha, results)
    if args.verify:
        compare(evidence, args.verify.read_text(encoding="utf-8"))
    print(encode(evidence))
    return int(evidence["offline"] != "pass")


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(f"H8 invalid: {error}", file=sys.stderr)
        sys.exit(2)
