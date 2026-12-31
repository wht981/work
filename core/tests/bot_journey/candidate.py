"""Check the regular B8 target at a reviewed local integration commit.

Run from the root: python3 -EsB core/tests/bot_journey/candidate.py B8 FULL_SHA
B1 through B7 filter cases in that same target. The commit must already
contain the suite and the Core APIs. No tests are injected into the archive.
"""
import argparse
from collections import Counter
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools/git_guard"))
from quiet import isolated

BASE = "40a0615b7f4c3780ae653ef55d69fc7c49b29c6e"
EXTRA = {
    1: "b8_c01_copy_only_readable_configuration",
    2: "b8_c02_availability_is_bound_to_the_bot_and_model",
    6: "b8_c06_resume_requires_current_grant",
    7: "b8_c07_memory_consumption_requires_current_selection_and_source",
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


def check(root, line):
    cases = range(1, 9) if line == "B8" else [int(line[1])]
    names = [f"b8_c{case:02}_{kind}" for case in cases for kind in ("normal", "reject")]
    if 3 in cases:
        names.append("changing_environment_keeps_local_history_and_draft")
    if 4 in cases:
        names.extend(CONTROLS)
    names.extend(EXTRA[i] for i in cases if i in EXTRA)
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
