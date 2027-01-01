"""Replay pooled synthetic observations against ACP without linking it to Core."""
import argparse
from collections import Counter
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "tools/git_guard"))
from quiet import isolated

BASE = "5f3bb6fd0671c2f1f014fff67b3db2671cc1b49e"
SOURCES = ("Cargo.toml", "Cargo.lock", "app", "core", "contracts", "runtime", "adapters")


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def export(tree, sha):
    if not re.fullmatch("[a-f0-9]{40}", sha) or git("cat-file", "-t", sha) != "commit":
        raise ValueError("expected a full candidate SHA")
    git("merge-base", "--is-ancestor", BASE, sha)
    if git("diff", "--name-only", BASE, sha, "--", "*.toml", "*.lock", "*/build.rs",
           "app/cargo.sh", "core/tests/conversation_journey"):
        raise ValueError("build inputs or shared fixture changed")
    entries = git("ls-tree", "-r", sha, "--", *SOURCES)
    if any(not line.startswith(("100644 blob ", "100755 blob ")) for line in entries.splitlines()):
        raise ValueError("unexpected file type")
    archive = tree / "src.tar"
    git("archive", "--format=tar", "-o", str(archive), sha, "--", *SOURCES)
    subprocess.run(["tar", "-xf", archive, "-C", tree], check=True)
    for name in ("wave_a8.rs", "wave_a8/discovery.rs", "wave_a8/pipe.rs", "wave_a8/protocol.rs"):
        target = tree / "core/tests" / name
        target.parent.mkdir(exist_ok=True)
        shutil.copyfile(ROOT / "core/tests" / name, target)
    replay = tree / "adapters/acp/tests/a8_replay.rs"
    shutil.copyfile(HERE / "replay.rs", replay)
    count = 1
    for task, module in (("319-opencode-bridge", "opencode"), ("320-kimi-bridge", "kimi")):
        if git("ls-tree", sha, "--", f"engineering/tasks/feature/{task}.json"):
            with replay.open("a", encoding="utf-8") as out:
                print(f"mod {module}_candidate {{", file=out)
                print((HERE / f"{module}.rs").read_text(encoding="utf-8"), file=out)
                print("}", file=out)
            count += 1
    return count


def run(tree, env, package, test, count):
    result = subprocess.run(
        ["sh", "app/cargo.sh", "test", "--locked", "--offline", "-j", "2", "-p", package,
         "--test", test, "--", "--nocapture", "--format", "pretty"],
        cwd=tree, env=env, text=True, stdout=subprocess.PIPE)
    lines = result.stdout.splitlines()
    for line in lines:
        if not line.startswith("A8-REPLAY "):
            print(line, flush=True)
    result.check_returncode()
    summary = f"test result: ok. {count} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;"
    if sum(line.startswith(summary) for line in lines) != 1:
        raise ValueError("incomplete test output")
    return lines


def extract(lines):
    rows = [json.loads(line.removeprefix("A8-REPLAY ")) for line in lines
            if line.startswith("A8-REPLAY ")]
    expected = Counter((c, lost) for c in ("opencode", "kimi-code") for lost in (False, True))
    if Counter((row["client"], row["lost"]) for row in rows) != expected:
        raise ValueError("incomplete or duplicate ACP evidence")
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sha", help="trusted candidate, defaults to HEAD")
    sha = parser.parse_args().sha or git("rev-parse", "HEAD")
    print("product", sha, "suite", git("rev-parse", "HEAD"),
          "dirty" if git("status", "--porcelain") else "clean", flush=True)
    with isolated() as env:
        tree = Path(env["WORK_TEST_ROOT"])
        count = export(tree, sha)
        env.update(A8_SYNTHETIC_REPLAY="1", CARGO_TARGET_DIR=str(tree / "target"))
        env.pop("A8_REQUIRE_NATIVE_DELTA", None)
        if git("ls-tree", sha, "--", "engineering/tasks/feature/318-codex-bridge.json"):
            env["A8_REQUIRE_NATIVE_DELTA"] = "1"
        lines = run(tree, env, "records", "wave_a8", 2)
        if "A8_REQUIRE_NATIVE_DELTA" in env and lines.count("A8 codex native_delta=1") != 1:
            raise ValueError("missing A3 delta")
        rows = extract(lines)
        (tree / "adapters/acp/tests/rows.json").write_text(json.dumps(rows), encoding="utf-8")
        run(tree, env, "mock-acp", "a8_replay", count)
    print("Synthetic only. ACP setup frames 2 per case, session/prompt writes 0. Real models 0.")


if __name__ == "__main__":
    main()
