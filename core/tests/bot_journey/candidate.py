"""B8 against ONE reviewed, immutable local commit, including new APIs.

Run from the root: python3 -EsB core/tests/bot_journey/candidate.py B2 FULL_SHA
B5 needs B4. Use B8 only on an already assembled candidate with all seven inputs.
No branch operations, production patches, client processes or network requests.
"""
import argparse
from collections import Counter
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools/git_guard"))
from quiet import isolated

BASE = "40a0615b7f4c3780ae653ef55d69fc7c49b29c6e"
SUITE = Path("core/tests/bot_journey")
EXTRA = {
    1: ("copy", "copy_only_readable_configuration"),
    2: ("availability", "availability_is_bound_to_the_bot_and_model"),
    7: ("pending", "memory_consumption_requires_current_selection_and_source"),
}
CONTROLS = ["ordinary_chat_keeps_unknown_after_reopen",
            "mismatched_configuration_cannot_spend_permission",
            "resume_does_not_reactivate_old_approval"]


def export(root, sha):
    if not re.fullmatch("[0-9a-f]{40}", sha):
        raise SystemExit("Supply a full local commit SHA")
    if subprocess.check_output(["git", "cat-file", "-t", sha]).strip() != b"commit":
        raise SystemExit("Expected a commit")
    subprocess.run(["git", "merge-base", "--is-ancestor", BASE, sha], check=True)
    subprocess.run(["git", "diff", "--exit-code", BASE, sha, "--", "*.toml", "*.lock",
                    "app/cargo.sh", "*/build.rs", ".cargo"], check=True)
    archive = root / "snapshot.tar"
    subprocess.run(["git", "archive", "-o", archive, sha, "--", "Cargo.toml",
                    "Cargo.lock", "app", "core", "runtime", "adapters", "contracts"], check=True)
    subprocess.run(["tar", "-xf", archive, "-C", root], check=True)
    (root / SUITE).mkdir(exist_ok=True)
    for path in [SUITE.with_suffix(".rs"), *SUITE.glob("*.rs")]:
        shutil.copyfile(path, root / path)


def check(root, line):
    cases = range(1, 9) if line == "B8" else [int(line[1])]
    names = [f"b8_c{case:02}_{kind}" for case in cases for kind in ("normal", "reject")]
    if 3 in cases:
        names.append("changing_environment_keeps_local_history_and_draft")
    if 4 in cases:
        names.extend(CONTROLS)
    # Register additional public APIs only on the commits that provide them.
    # A missing API on those inputs must fail compilation.
    with (root / SUITE.with_suffix(".rs")).open("a", encoding="utf-8") as entry:
        for case in cases:
            if case in EXTRA:
                module, test = EXTRA[case]
                print(f'#[path = "bot_journey/{module}.rs"] mod {module};', file=entry)
                names.append(test)
    with isolated() as env:
        env.update(CARGO_NET_OFFLINE="true", CARGO_TARGET_DIR=str(root / "target"))
        result = subprocess.run(
            ["sh", "app/cargo.sh", "test", "--offline", "--locked", "-p", "records",
             "--test", "bot_journey", "--color", "never", "--", "--format", "pretty", *names],
            cwd=root, env=env, text=True, stdout=subprocess.PIPE)
    print(result.stdout, end="", flush=True)
    result.check_returncode()
    found = re.findall(r"^test (?:\w+::)*(\w+) \.\.\. ok$", result.stdout, re.M)
    if Counter(found) != Counter(names):
        raise SystemExit(f"Expected {names}, got {found}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("line", choices=[f"B{n}" for n in range(1, 9)])
    parser.add_argument("sha")
    args = parser.parse_args()
    print(args.line, args.sha, flush=True)
    Path("target").mkdir(exist_ok=True)
    with TemporaryDirectory(dir=Path("target").resolve(), prefix="b8-") as directory:
        snapshot = Path(directory)
        export(snapshot, args.sha)
        check(snapshot, args.line)
