"""Run W8 against one reviewed local commit. No checkout, merge or reference updates.

From the repository root: python3 -EsB core/tests/continuity_journey/candidate.py W2 SHA
Use W8 only with an already assembled commit. This complements continuity.py:
the extra checks call APIs that do not exist on the shared planning commit.
"""
import argparse
from collections import Counter
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / 'tools/git_guard'))
from quiet import isolated

BASE = "74251ba9d6915b4e3a3415b0441acba46acc30bf"
CASES = {"W1": [1], "W2": [2], "W3": [3, 4, 5], "W4": [6],
         "W5": [7], "W6": [8, 10], "W7": [9], "W8": list(range(1, 11))}
SUITE = Path("core/tests/continuity_journey")


def export(root, sha):
    if not re.fullmatch("[0-9a-f]{40}", sha):
        raise SystemExit("Expected a full trusted local commit SHA")
    if subprocess.check_output(["git", "cat-file", "-t", sha]).strip() != b"commit":
        raise SystemExit("A commit is required")
    subprocess.run(["git", "merge-base", "--is-ancestor", BASE, sha], check=True)
    subprocess.run(["git", "diff", "--exit-code", BASE, sha, "--", "*.toml", "*.lock",
                    "app/cargo.sh", "*/build.rs", ".cargo"], check=True)
    archive = root / "source.tar"
    subprocess.run(["git", "archive", "--format=tar", "-o", archive, sha, "--",
                    "Cargo.toml", "Cargo.lock", "app", "core", "runtime", "adapters",
                    "contracts"], check=True)
    subprocess.run(["tar", "-xf", archive, "-C", root], check=True)
    (root / SUITE).mkdir(exist_ok=True)
    for module in SUITE.glob("*.rs"):
        shutil.copyfile(module, root / module)


def check(root, package, path, cases, extra):
    entry = root / path
    shutil.copyfile(path, entry)
    names = [f"w8_s{n:02}_{kind}" for n in cases for kind in ("normal", "reject")]
    with entry.open("a", encoding="utf-8") as out:
        for source, tests in extra.items():
            # Extra cases share only the public test setup of their own package.
            folder = entry.with_suffix("")
            folder.mkdir(exist_ok=True)
            shutil.copyfile(SUITE / (source + ".rs"), folder / (source + ".rs"))
            print(f'\n#[path = "continuity_journey/{source}.rs"] mod {source};', file=out)
            names.extend(tests)
    cmd = ["sh", "app/cargo.sh", "test", "--locked", "--offline",
           "-p", package, "--test", "continuity_journey", "--", "--format", "pretty", *names]
    with isolated() as env:
        env.update(CARGO_NET_OFFLINE="true", CARGO_TARGET_DIR=str(root / "target"))
        result = subprocess.run(cmd, env=env, cwd=root, text=True, stdout=subprocess.PIPE)
    print(result.stdout, flush=True)
    result.check_returncode()
    passed = re.findall(r"^test (?:\w+::)*(\w+) \.\.\. ok$", result.stdout, re.M)
    if Counter(passed) != Counter(names):
        raise SystemExit(f"{package}: expected {names}, got {passed}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("line", choices=CASES)
    parser.add_argument("sha", help="Reviewed commit to compile and execute offline")
    args = parser.parse_args()
    print(args.line, args.sha, flush=True)
    cases = CASES[args.line]
    cargo = Path("target").resolve()
    cargo.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="w8-check-", dir=cargo) as temporary:
        root = Path(temporary)
        export(root, args.sha)
        extra = {}
        if 2 in cases:
            extra["choice"] = ["choice_is_local_and_confirmation_consumes_only_the_current_preview"]
        if 3 in cases:
            extra["pages"] = ["codex_pages_remain_bound_to_their_original_reader"]
            check(root, "mock-acp", "adapters/acp/tests/continuity_journey.rs", [4, 5],
                  {"read_only": ["opencode_history_is_unavailable", "kimi_history_is_unavailable"]})
        if 6 in cases:
            extra["delivery"] = ["native_delivery_is_fenced_by_subscription_and_generation"]
        check(root, "records", SUITE.with_suffix(".rs"), [n for n in cases if n not in (4, 5)], extra)


if __name__ == "__main__":
    main()
