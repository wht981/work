"""Closed exercise: fresh disposable repositories, no caller-supplied paths or refs."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import json
import subprocess
import sys
import tempfile

from dashboard.common import require
from flow.permit import apply
from lifecycle import record
from .preview import isolated


def rehearse():
    """Use the actual offline claim lock and preview. This never accepts a real target."""
    with tempfile.TemporaryDirectory(prefix="work-drill-") as tmp:
        root = Path(tmp).resolve()
        env = isolated(root)
        main, remote = root / "source", root / "mirror.git"
        tools = Path(__file__).resolve().parents[2]
        main.mkdir()
        remote.mkdir()

        def run(cwd, *args, check=True):
            require(cwd.parent == root and not cwd.is_symlink())
            return subprocess.run(args, cwd=cwd, env=env, text=True, capture_output=True,
                                  timeout=30, check=check)

        def git(cwd, *args):
            return run(cwd, "git", *args).stdout.strip()

        def commit(cwd, path, value):
            (cwd / path).write_text(value)
            git(cwd, "add", "--", path)
            git(cwd, "commit", "-qm", "test: local fixture")
            return git(cwd, "rev-parse", "HEAD")

        git(main, "init", "-qb", "main")
        git(remote, "init", "--bare", "-qb", "main")
        (main / "contracts").mkdir()
        commit(main, "contracts/model.json", '{"entry":"candidate"}')
        base = commit(main, "plan.md", "original")
        workers = [root / name for name in ("one", "two")]
        for worker in workers:
            git(main, "worktree", "add", "-qb", "feature/501-" + worker.name, str(worker), base)

        def claim(worker):
            return run(worker, sys.executable, "-EsB", str(tools / "lifecycle.py"), "start",
                       "--offline", "--owner", worker.name, "--scope", "plan.md", "--goal", "exercise",
                       "--depends", base, "--acceptance", "local", check=False)

        with ThreadPoolExecutor(max_workers=2) as pool:
            outcomes = list(pool.map(claim, workers))
        require(sum(r.returncode == 0 for r in outcomes) == 1)
        require(any("同一工单" in r.stderr for r in outcomes if r.returncode))
        winner = workers[next(i for i, r in enumerate(outcomes) if not r.returncode)]
        branch = "feature/501-" + winner.name
        path = record(branch)
        # Process stopped between claim and commit. Another start must not replace the claim.
        original = (winner / path).read_bytes()
        require(claim(winner).returncode != 0 and (winner / path).read_bytes() == original)
        task = json.loads(original)
        require(task["owner"] == winner.name and task["base"] == base)
        git(winner, "add", "--", path)
        head = commit(winner, "plan.md", "candidate")

        def preview():
            code = ("import sys;sys.path.insert(0,sys.argv[1]);"
                    "from flow.backup import command;sys.exit(command(['--json']))")
            return json.loads(run(winner, sys.executable, "-EsB", "-c", code, str(tools)).stdout)

        (main / "docs").mkdir()
        for i in range(12):
            tip = commit(main, "docs/guide.md", str(i))

        def sync(expected, authorized):
            data = preview()
            if not (authorized and (data["head"], data["main"]) == expected
                    and data["branch"] == branch and data["impact"]["valid"]
                    and data["impact"]["merge"]["state"] == "clean"
                    and not data["dirty"] and not data["operations"]):
                return False
            git(winner, "merge", "--no-ff", "-qm", "test: synchronize", expected[1])
            return True

        long_lag = preview()["impact"]
        require(long_lag["sync"]["behind"] == 12 and long_lag["merge"]["state"] == "clean")
        require(not sync((head, tip), False))
        require(not sync((head, base), True))
        (winner / "draft").write_text("keep")
        require(not sync((head, tip), True) and (winner / "draft").read_text() == "keep")
        (winner / "draft").unlink()
        require(sync((head, tip), True))
        synced = git(winner, "rev-parse", "HEAD")
        require(git(winner, "show", "-s", "--format=%P", synced).split() == [head, tip])
        # No textual overlap, but a new contract still calls for semantic review.
        entry = git(winner, "show", synced + ":plan.md")
        def accepts(revision):
            model = json.loads(git(main, "show", revision + ":contracts/model.json"))
            return model["entry"] == entry
        new_model = commit(main, "contracts/model.json", '{"entry":"renamed"}')
        require(accepts(tip) and not accepts(new_model))
        short = preview()["impact"]
        require(short["sync"]["behind"] == 1 and short["merge"]["state"] == "clean"
                and short["risk"]["level"] == "L2")
        divergent = commit(main, "plan.md", "competing")
        collision = preview()["impact"]["merge"]
        require(collision["state"] == "conflict" and "plan.md" in collision["paths"])
        require(not sync((synced, divergent), True) and git(winner, "rev-parse", "HEAD") == synced)

        # Independent exercise uses a fresh, up-to-date task and an empty local bare repository.
        demo = root / "backup"
        name = "feature/502-backup"
        ref = "refs/heads/" + name
        git(main, "worktree", "add", "-qb", name, str(demo), divergent)
        candidate = commit(demo, "local.md", "local")
        scope = dict(action="push", issue=502, branch=name, head=candidate, main=divergent)
        permits, sends = {}, []
        apply(permits, "record", "test", scope, 1, 5, "fixture-approval")

        def readback():
            rows = git(demo, "ls-remote", "--heads", str(remote), ref).splitlines()
            return rows[0].split()[0] if len(rows) == 1 and rows[0].split()[1] == ref else None

        def backup(destination, lost=False):
            if destination != ref:
                return "refused"
            seen = readback()
            if seen:
                return "confirmed" if seen == candidate else "stop"
            if permits["test"]["state"] != "recorded":
                return "unknown"
            require(git(demo, "branch", "--show-current") == name
                    and git(demo, "rev-parse", "HEAD") == candidate
                    and git(demo, "rev-parse", "main") == divergent
                    and not git(demo, "status", "--porcelain"))
            apply(permits, "consume", "test", scope, 2)
            sends.append(candidate)
            git(demo, "push", str(remote), candidate + ":" + ref)
            return "unknown" if lost else ("confirmed" if readback() == candidate else "unknown")

        require(readback() is None and backup("refs/heads/main") == "refused")
        require(backup(ref, lost=True) == "unknown")
        require(backup(ref) == backup(ref) == "confirmed" and sends == [candidate])
        require(git(remote, "show-ref", "--heads") == candidate + " " + ref)
        return dict(mode="isolated", claims=1, resumed=True, synchronized_from=head,
                    synchronized_to=synced, behind=12, short_risk="L2", conflict="plan.md",
                    incompatible_after_one=True, dirty_refused=True, unauthorized_refused=True, branch=name, sends=len(sends),
                    after_timeout="unknown", readback=readback(), candidate=candidate)
