"""Disposable rehearsal. No argument accepts a repository, path, ref or command."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

from dashboard.common import require
from flow.permit import apply
from .preview import REF_FORMAT, digest, exact_ref, status

OBJECTS = ("worktree", "local", "remote")


def scope(action, target, snapshot):
    """No mutation capability. A permit only covers one exact observed state."""
    require(action in ("remove", "restore") and target in OBJECTS)
    require(snapshot["online"] is True and snapshot["occupied"] is False)
    require(snapshot["anchor"] == snapshot["head"] and snapshot["head"])
    require(not any(snapshot["changes"].values()) and not snapshot["unique"])
    require(snapshot[target] == (snapshot["head"] if action == "remove" else None))
    if target == "worktree":
        require(snapshot["local"] == snapshot["head"])
    if target == "local":
        require(snapshot["worktree"] is None)
    return dict(action=action, target=target, pin=digest(snapshot))


def rehearse():
    with tempfile.TemporaryDirectory(prefix="work-archive-") as tmp:
        # All writable handles stay inside this call. Even the "remote" is a local bare repo.
        root = Path(tmp).resolve()
        repo, tree, bare = root / "repo", root / "tree", root / "bare"
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(HOME=tmp, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
                   GIT_TERMINAL_PROMPT="0", GIT_ALLOW_PROTOCOL="file", GIT_OPTIONAL_LOCKS="0")

        def run(path, *args):
            require(path in (root, repo, bare, tree) and path.resolve() == path)
            return subprocess.run(["git", "-c", "core.hooksPath=/dev/null", *args],
                                  cwd=path, env=env, check=True, capture_output=True,
                                  timeout=15, text=True).stdout.strip()

        branch = "test/1-sample"
        ref = "refs/heads/" + branch
        run(root, "init", "-q", "-b", "main", "repo")
        run(repo, "-c", "user.name=Fixture", "-c", "user.email=test@example.org",
            "commit", "-qm", "base", "--allow-empty")
        run(repo, "worktree", "add", "-qb", branch, str(tree))
        (tree / "sample").write_bytes(b"offline\n")
        run(tree, "add", "sample")
        run(tree, "-c", "user.name=Fixture", "-c", "user.email=test@example.org",
            "commit", "-qm", "fixture")
        head = run(tree, "rev-parse", "HEAD")
        run(root, "clone", "-q", "--bare", "--no-local", str(repo), "bare")
        anchor = "refs/archive/work/" + branch + "/" + head
        for path in (repo, bare):
            run(path, "update-ref", anchor, head, "0"*40)
        journal = root / "journal.json"
        archive = dict(branch=branch, head=head, tree=run(repo, "rev-parse", head + "^{tree}"),
                       location=tree.name, anchor=anchor, events=[])
        journal.write_text(json.dumps(archive))

        def observe():
            def read(path, name):
                rows = run(path, "for-each-ref", REF_FORMAT, name)
                if not rows:
                    return None
                require(exact_ref(rows, name, head))
                return head
            require(read(bare, anchor) == head and read(repo, anchor) == head)
            state = dict(local=read(repo, ref), remote=read(bare, ref), worktree=None,
                         changes={}, occupied=False, online=True, anchor=head, head=head, unique=False)
            if tree.exists():
                require(run(tree, "symbolic-ref", "HEAD") == ref)
                state.update(worktree=run(tree, "rev-parse", "HEAD"), changes=status(tree),
                             occupied="\nlocked" in run(repo, "worktree", "list", "--porcelain"))
            return state

        def change(action, target, event):
            saved = json.loads(journal.read_text())
            require(saved["branch"] == branch and saved["location"] == tree.name)
            require(saved["head"] == head and saved["anchor"] == anchor)
            require(run(repo, "rev-parse", anchor + "^{tree}") == saved["tree"])
            current = observe()
            require(scope(action, target, current) == event["scope"])
            if target == "worktree":
                if action == "remove":
                    run(repo, "worktree", "remove", str(tree))
                else:
                    run(repo, "worktree", "add", str(tree), saved["branch"])
            else:
                path = repo if target == "local" else bare
                if action == "remove":
                    run(path, "update-ref", "-d", ref, head)
                else:
                    run(path, "update-ref", ref, saved["head"], "0"*40)

        permits = {}
        for action, targets in (("remove", OBJECTS), ("restore", reversed(OBJECTS))):
            for target in targets:
                before = observe()
                planned = scope(action, target, before)
                key = action + "-" + target
                apply(permits, "record", key, planned, 1, 5, "fixture/" + key)
                apply(permits, "consume", key, scope(action, target, observe()), 2)
                event = dict(scope=planned, actor="fixture", approval=permits[key]["reference"],
                             before=before[target], expected=head if action == "restore" else None,
                             result="unknown")
                archive["events"].append(event)
                journal.write_text(json.dumps(archive))
                change(action, target, event)
                # Lose the caller's result. Resume exclusively from the journal and live refs.
                archive = json.loads(journal.read_text())
                event = archive["events"][-1]
                event["after"] = observe()[target]
                require(event["after"] == event["expected"])
                event["result"] = "verified_after_timeout"
                journal.write_text(json.dumps(archive))
                try:
                    apply(permits, "consume", key, planned, 3)
                except SystemExit:
                    continue
                raise ValueError("permit replay")
        final = observe()
        require(all(final[k] == head for k in OBJECTS) and not any(final["changes"].values()))
        require(run(tree, "write-tree") == archive["tree"] and (tree / "sample").read_bytes() == b"offline\n")
        return dict(mode="temporary_only", matches=True, archive=archive)
