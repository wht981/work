"""Read-only GitHub proof. Run only the version exported from the PR base."""
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

REPO = "wht981/work"
WORKFLOW = ".github/workflows/git-policy.yml"
MARK = "Runner matches verification key"
FULL = ("Check candidate policy and merge diff", "Exercise Git hooks and lifecycle checks",
        "Verify quiet browser and desktop defaults without desktop access",
        "Validate records, links and application when present")


def output(*cmd, cwd=None):
    return subprocess.check_output(cmd, cwd=cwd, text=True, stderr=subprocess.DEVNULL,
                                   timeout=15).strip()


def api(route):
    return json.loads(output("gh", "api", "--hostname", "github.com",
                             f"repos/{REPO}/actions/{route}"))


def digest(data):
    return hashlib.sha256(json.dumps(data, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def fingerprint():
    # Never run a repository tool or rustup override in the metadata job.
    values = {k: os.environ[k] for k in ("ImageOS", "ImageVersion", "RUNNER_ARCH", "RUNNER_OS")}
    with tempfile.TemporaryDirectory() as root:
        for tool in ("node", "npm", "python3", "cargo", "rustc", "git", "google-chrome"):
            values[tool] = output(tool, "--version", cwd=root)
        values["clippy"] = output("cargo", "clippy", "--version", cwd=root)
    if not all(values.values()):
        raise ValueError("unknown runner")
    return digest(values)


def key(info, tools):
    return digest({"version": 1, "inputs": info, "runner": tools})


def context(event):
    pr = event["pull_request"]
    base, head = pr["base"], pr["head"]
    if (os.environ["GITHUB_EVENT_NAME"] != "pull_request" or os.environ["GITHUB_REPOSITORY"] != REPO
            or head["repo"]["full_name"] != REPO or base["repo"]["full_name"] != REPO
            or base["ref"] != "main" or event["action"] not in
            ("opened", "synchronize", "reopened", "edited", "ready_for_review")):
        raise ValueError("wrong source")
    a, b = base["sha"], head["sha"]
    parents = output("git", "show", "-s", "--format=%P", "HEAD").split()
    if parents != [a, b] or output("git", "rev-parse", "HEAD") != os.environ["GITHUB_SHA"]:
        raise ValueError("unverified merge")
    # Bootstrap and changes to the rules always execute every step.
    paths = output("git", "diff", "--name-only", a, "HEAD", "--", ".github/", "tools/git_guard/",
                   "tools/quiet/", ".codex/", "AGENTS.md")
    if paths or output("git", "diff", "--name-only", a, b, "--", WORKFLOW):
        raise ValueError("policy changed")
    git = lambda *args: output("git", *args)
    return dict(repo=REPO, pr=pr["number"], branch=head["ref"], base=a, head=b,
                tree=git("rev-parse", "HEAD^{tree}"),
                locks=git("ls-tree", "-r", "HEAD", "--", "package-lock.json", "Cargo.lock"),
                rules=git("ls-tree", "HEAD", "--", "tools/git_guard", "tools/quiet", WORKFLOW))


def candidate(run, ctx, current_id, workflow_id, now):
    return (run["id"] < current_id and run["workflow_id"] == workflow_id
            and run["path"] == WORKFLOW and run["event"] == "pull_request"
            and run["run_attempt"] == 1 and run["status"] == "completed"
            and run["conclusion"] == "success" and run["head_sha"] == ctx["head"]
            and run["head_branch"] == ctx["branch"]
            and run["repository"]["full_name"] == run["head_repository"]["full_name"] == REPO
            and 0 <= (now - datetime.fromisoformat(run["updated_at"].replace("Z", "+00:00"))).total_seconds() < 86400
            and any(p["number"] == ctx["pr"] and p["base"]["sha"] == ctx["base"]
                    and p["head"]["sha"] == ctx["head"] for p in run["pull_requests"]))


def complete_job(jobs, run, name):
    matches = [j for j in jobs["jobs"] if j["name"] == name]
    if len(matches) != 1:
        return None
    job = matches[0]
    if (job["status"] == "completed" and job["conclusion"] == "success"
            and job["run_id"] == run["id"] and job["run_attempt"] == 1
            and job["head_sha"] == run["head_sha"]):
        return job
    return None


def verified(jobs, run, stamp):
    # Never mint a receipt for a reused job. Follow the history back to a full suite.
    if (not re.fullmatch("[a-f0-9]{64}", stamp)
            or jobs["total_count"] != 3 or len(jobs["jobs"]) != 3
            or not complete_job(jobs, run, "metadata")
            or not complete_job(jobs, run, "work-git-policy")):
        return "invalid"
    job = complete_job(jobs, run, "work-full-" + stamp)
    if not job:
        return "reused" if complete_job(jobs, run, "work-reused-" + stamp) else "invalid"
    passed = [s["name"] for s in job["steps"] if s["conclusion"] == "success"]
    if len(passed) == len(job["steps"]) and all(passed.count(name) == 1 for name in (MARK, *FULL)):
        return "full"
    return "invalid"


def find(ctx, stamp, run_id):
    workflow = api("workflows/git-policy.yml")
    if workflow["path"] != WORKFLOW or workflow["state"] != "active":
        return None
    runs = api(f'workflows/{workflow["id"]}/runs?event=pull_request&head_sha={ctx["head"]}&per_page=100')
    if len(runs["workflow_runs"]) != runs["total_count"]:
        return None
    prior = [r for r in runs["workflow_runs"] if r["id"] < run_id]
    for run in sorted(prior, key=lambda r: -r["id"]):
        # Retry failures with a fresh full suite. Only skip past proven reused runs.
        if not candidate(run, ctx, run_id, workflow["id"], datetime.now(timezone.utc)):
            return None
        jobs = api(f'runs/{run["id"]}/attempts/1/jobs?per_page=100')
        proof = verified(jobs, run, stamp)
        if proof == "full":
            return run["id"]
        if proof != "reused":
            return None
    return None


def main(mode):
    stamp, source, matches = "uncached", None, False
    try:
        info = context(json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text()))
        stamp = key(info, fingerprint())
        if mode == "lookup" and os.environ["GITHUB_RUN_ATTEMPT"] == "1":
            source = find(info, stamp, int(os.environ["GITHUB_RUN_ID"]))
        if mode == "confirm":
            matches = os.environ["EXPECTED_KEY"] == stamp
    except (ValueError, KeyError, OSError, TypeError, AttributeError, subprocess.SubprocessError):
        print("Full validation required. No verifiable matching result.")
    with open(os.environ["GITHUB_OUTPUT"], "a") as stream:
        if mode == "lookup":
            print(f"key={stamp}", file=stream)
            print("reuse=" + ("yes" if source else "no"), file=stream)
        else:
            print("match=" + ("yes" if matches else "no"), file=stream)
    if source:
        print(f"Reused https://github.com/{REPO}/actions/runs/{source}")


if __name__ == "__main__":
    main(sys.argv[1])
