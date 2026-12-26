"""Only the installed baseline inspects untrusted Git objects."""
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile

import lifecycle

from .repository import command, environment

POLICY = Path(lifecycle.__file__).resolve().parent
STEPS = {
    "install": ["npm", "ci", "--offline", "--ignore-scripts", "--no-audit", "--no-fund"],
    "contract": ["npm", "run", "test:contract"],
    "build": ["npm", "run", "build"],
    "cross-module": ["npm", "run", "test:records"],
    "regression": ["npm", "test"],
}


def evidence_for(step):
    """Use a fixed field order independent of the order of JSON object keys."""
    name, status = step["name"], step["status"]
    if status != "passed":
        fields = [k for k in step if k not in ("name", "status", "paths")]
    elif name.startswith("merge-"):
        fields = ("branch", "left", "right", "result")
    elif name == "architecture":
        fields = ("commit", "exitCode")
    else:
        fields = ("exitCode", "tree")
    return " ".join([name, status, *(f"{key}={step.get(key)}" for key in fields)])


def record(report, name, status, **meta):
    step = dict(name=name, status=status, **meta)
    report["checks"].append(step)
    report["evidence"].append(evidence_for(step))


def inspect(db, commit, report):
    # Never import from the composed tree, including on Python 3.9.
    code = ("import sys; sys.path.insert(0, sys.argv[1]); "
            "import backend; backend.check(sys.argv[2])")
    proc = command([sys.executable, "-ISB", "-c", code, str(POLICY), commit],
                   env=db.env, cwd=db.cwd)
    record(report, "architecture", "passed" if not proc.returncode else "failed",
           commit=commit, exitCode=proc.returncode)
    return proc.returncode == 0


def run_command(args, cwd, env):
    with subprocess.Popen(args, cwd=cwd, env=env, start_new_session=True,
                          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL) as process:
        try:
            return process.wait(timeout=1200)
        finally:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass


def suite(db, commit, report, trusted):
    tree = report["treeSha"]
    if trusted != tree:
        for name in STEPS:
            record(report, name, "incomplete", reason="tree-not-trusted")
        return
    with tempfile.TemporaryDirectory(prefix="suite-", dir=db.cwd.parent) as directory:
        root = Path(directory)
        repo = root / "combined"
        db.export(commit, repo)
        env = environment(root)
        env.update(CI="1", WORK_QUIET="1", HEADLESS="1", BROWSER="none",
                   PLAYWRIGHT_HTML_OPEN="never", PORT="0", TMPDIR=str(root),
                   WORK_TEST_ROOT=str(root), CARGO_NET_OFFLINE="true", npm_config_offline="true")
        if "WORK_REHEARSAL_CACHE" in os.environ:
            cache = Path(os.environ["WORK_REHEARSAL_CACHE"]).resolve(strict=True)
            env.update(CARGO_HOME=str(cache / "cargo"), RUSTUP_HOME=str(cache / "rustup"),
                       npm_config_cache=str(cache / "npm"))
        command(["git", "init", "--template=", "-q"], cwd=repo, env=env, check=True)
        command(["git", "add", "-f", "."], cwd=repo, env=env, check=True)
        for name, args in STEPS.items():
            try:
                code = run_command(args, repo, env)
            except (OSError, subprocess.TimeoutExpired):
                record(report, name, "incomplete", reason="missing-tool-or-timeout")
                break
            record(report, name, "failed" if code else "passed", exitCode=code, tree=tree)
            if code:
                break


def compose(db, report, previous=None):
    base = head = report["baseSha"]
    previous = previous or {}
    saved = {x["sha"]: x for x in previous.get("individual", [])
             if previous.get("baseSha") == base and x.get("status") == "passed"}
    report["individual"] = []
    for i, c in enumerate(report["candidates"]):
        sha = c["sha"]
        if sha in saved:
            item = dict(saved[sha], reused=True)
        else:
            single, paths = db.merge(base, sha)
            item = dict(sha=sha, status="passed" if single else "failed", paths=paths,
                        reused=False)
        report["individual"].append(item)
        merged, paths = db.merge(head, sha)
        record(report, f"merge-{i+1}", "passed" if merged else "failed",
               branch=c["branch"], left=head, right=sha, result=merged, paths=paths)
        if not merged:
            return None
        head = merged
    report["treeSha"] = db.git("rev-parse", head + "^{tree}")
    report["combinationSha"] = head
    return head
