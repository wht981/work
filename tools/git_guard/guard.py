#!/usr/bin/env python3
"""Work Git policy. Only depends on Git and Python 3.9+."""
import os
from pathlib import Path
import re
import subprocess
import sys

from issues import commit_message, number
from quiet import check_text, relevant
import api_domains as api

P0 = dict(zip(("p0/6-a-desktop", "p0/7-b-records", "p0/8-c-codex", "p0/9-d-experience",
               "p0/10-e-references", "p0/11-f-validation"), "ABCDEF"))
SCOPES = {branch: (f"engineering/p0/{letter}/",) for branch, letter in P0.items()}
SCOPES.update({branch: (api.ROOT + domain + "/",) for branch, domain in api.BRANCHES.items()})
SCOPES.update({
    "integration/63-api-contracts": ("contracts/", "engineering/decisions/",),
    "test/64-api-chat-fixtures": ("tools/api-fixtures/chat/",),
    "test/65-api-event-fixtures": ("tools/api-fixtures/events/",),
    "feature/66-api-chat": ("core/src/chat/",),
    "feature/67-api-project": ("core/src/project/",),
    "feature/68-api-files": ("core/src/materials/",),
    "feature/69-api-harness": ("core/src/harness/",),
    "feature/70-api-execution": ("core/src/dispatch/",),
    "feature/71-api-coordination": ("core/src/coordination/",),
    "feature/72-api-delivery": ("core/src/delivery/",),
    "feature/73-api-events": ("core/src/events/",),
    "integration/74-api-compose": ("core/", "contracts/", "tools/api-fixtures/", "engineering/decisions/",),
    "feature/14-return-to-reading": ("ui/",),
    "feature/15-evidence-and-decisions": ("core/",),
    "integration/16-codex-read-only": ("adapters/codex/",),
    "feature/26-process-pool": ("runtime/process-pool/",),
    "docs/12-p0-review": ("engineering/p0/REVIEW.md",),
})
BRANCH = re.compile(r"(feature|fix|test|docs|chore|refactor|foundation|integration|ci|research)/[1-9][0-9]*-[a-z0-9]+(?:-[a-z0-9]+)*")
SUBJECT = re.compile(r"(feat|fix|docs|test|refactor|build|ci|perf|style|chore|revert)(\([a-z0-9._/-]+\))?!?: \S.*")
SENSITIVE = {".env", ".npmrc", ".netrc", ".pypirc", "id_rsa", "id_ed25519",
             "credentials.json", "auth.json", "credentials", ".git-credentials"}
SECRET = re.compile(rb"-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY-----|(?:gh[pousr]_|github_pat_|sk-proj-)[0-9A-Za-z_-]{30,}")


def require(ok, message):
    if not ok:
        raise SystemExit("Work Git: " + message)


def git(*args):
    return subprocess.check_output(["git", *args])


def value(*args):
    return os.fsdecode(git(*args)).strip()


def exists(ref):
    return subprocess.run(["git", "rev-parse", "--verify", "--quiet", ref],
                          stdout=subprocess.DEVNULL).returncode == 0


def ancestor(old, new):
    return subprocess.run(["git", "merge-base", "--is-ancestor", old, new]).returncode == 0


def fixed_branch(branch):
    """Follow-up PRs may suffix the name, never expand the assigned scope."""
    for name in SCOPES:
        if number(branch) == number(name):
            require(branch == name or branch.startswith(name + "-"), f"指定工单须使用分支 {name} 或其后续分支")
            return name
    return branch


def check_branch(branch):
    require(BRANCH.fullmatch(branch) or re.fullmatch(r"p0/[1-9][0-9]*-[a-z0-9]+(?:-[a-z0-9]+)*", branch) and any(branch == k or branch.startswith(k + "-") for k in P0),
            f"禁止在 {branch or 'detached HEAD'} 提交。请使用任务分支，见 engineering/GIT.md。")


def check_subject(subject):
    require(SUBJECT.fullmatch(subject), "提交标题应为 type(scope): 简要说明，收到 " + repr(subject))


def check_path(branch, path):
    if path == "engineering/tasks/" + branch + ".json":
        return
    fixed = fixed_branch(branch)
    if path.casefold().startswith(api.ROOT):
        require(fixed in api.BRANCHES, f"领域设计只允许对应工单写入 {path}")
    allowed = SCOPES.get(fixed)
    if allowed:
        require(any(path.startswith(p) if p.endswith("/") else path == p for p in allowed),
                f"{branch} 越界修改 {path!r}，只允许 {allowed}")
    elif path.startswith("engineering/p0/"):
        require(branch.startswith("integration/"), "P0 交付必须使用指定分支")
    if branch.startswith(("feature/", "fix/", "test/", "refactor/")):
        require(not path.startswith((".github/", "tools/git_guard/")) and
                path not in {"AGENTS.md", "package.json", "package-lock.json",
                             "pnpm-lock.yaml", "yarn.lock", "bun.lock", "bun.lockb"},
                f"公共配置 {path} 由集成会话管理")


def check_diff(branch, *revisions):
    # Treat renames as deletion plus creation so both paths are checked.
    args = ["diff", "--no-ext-diff", "--no-renames", *revisions]
    git(*args, "--check", "--")
    paths = git(*args, "--name-only", "-z", "--").split(b"\0")
    changed = {os.fsdecode(p) for p in paths if p}
    for raw in filter(None, paths):
        check_path(branch, os.fsdecode(raw))
    for raw in filter(None, git(*args, "--name-only", "--diff-filter=ACMT", "-z", "--").split(b"\0")):
        path = os.fsdecode(raw)
        if relevant(path):
            # Read the exact index/tree under review, never a worktree override.
            ref = "" if "--cached" in revisions else revisions[-1]
            check_text(path, git("cat-file", "blob", f"{ref}:{path}").decode("utf-8", "replace"))
        parts = path.lower().split("/")
        name = parts[-1]
        require(not set(parts).intersection({"node_modules", ".venv", "__pycache__", ".ssh", ".aws"}),
                f"禁止提交本地依赖或凭证目录 {path!r}")
        require(name not in SENSITIVE and not name.endswith((".p12", ".pfx", ".key", ".pem")) and
                (not name.startswith(".env.") or name in {".env.example", ".env.template"}),
                f"疑似敏感文件 {path!r}")
    patch = git(*args, "--no-textconv", "--unified=0", "--")
    require(not any(line.startswith(b"+") and SECRET.search(line) for line in patch.splitlines()),
            "新增内容疑似包含令牌或私钥，请改为脱敏样例")
    return changed


def check_range(branch, base, head):
    check_branch(branch)
    from lifecycle import validate
    changes = set()
    start = value("merge-base", base, head)
    for sha in value("rev-list", "--no-merges", f"{start}..{head}", f"^{base}").splitlines():
        check_subject(value("show", "-s", "--format=%s", sha))
        commit_message(value("show", "-s", "--format=%B", sha), number(branch))
        changes.update(check_diff(branch, sha + "^", sha))
    changes.update(check_diff(branch, start, head))
    fixed = fixed_branch(branch)
    if fixed in P0:
        handoff = f"engineering/p0/{P0[fixed]}/HANDOFF.md"
        require(exists(f"{head}:{handoff}") and git("show", f"{head}:{handoff}").strip(),
                f"交付前请补齐 {handoff}")
    validate(branch, base, head, changes)
    from backend import check
    check(head, base=start)
    import source_size
    source_size.check(start, head)
    api.check(head, api.BRANCHES.get(fixed))


def check_push(*remote):
    branch = value("branch", "--show-current")
    for line in sys.stdin:
        source, sha, target, old = line.split()
        require(target != "refs/heads/main", "禁止直接推送或删除 main，请走 PR")
        require(set(sha) != {"0"}, "禁止推送删除操作")
        check_branch(branch)
        require(target == "refs/heads/" + branch and sha == value("rev-parse", "HEAD"),
                "只允许当前任务 HEAD 推送到同名分支")
        from flow.archive.watch import check_publication
        check_publication(branch, remote, set(old) == {"0"})
        require(set(old) == {"0"} or ancestor(old, sha), "禁止非快进推送，请先同步")
        base = "refs/remotes/origin/main" if exists("refs/remotes/origin/main") else "refs/heads/main"
        check_range(branch, base, sha)


def check_refs(phase):
    if phase not in ("prepared", "committed"):
        return
    tracking = []
    for line in sys.stdin:
        old, new, ref = line.split()
        # Record existing tracking refs before prune, new refs only after commit.
        if ref.startswith("refs/remotes/origin/"):
            oid = old if phase == "prepared" else new
            # Unconditional deletes can report zero for both values. Consult the
            # still-live ref, not just the transaction's optional expected value.
            deleting = phase == "prepared" and set(new) == {"0"} and exists(ref)
            if deleting or (re.fullmatch("[0-9a-f]{40}", oid) and set(oid) != {"0"}):
                tracking.append(ref.removeprefix("refs/remotes/origin/"))
        if phase != "prepared" or ref != "refs/heads/main":
            continue
        require(set(new) != {"0"}, "禁止删除本地主线")
        require(exists("refs/remotes/origin/main") and new == value("rev-parse", "refs/remotes/origin/main")
                and (set(old) == {"0"} or ancestor(old, new)),
                "本地 main 只允许快进到已获取的 origin/main")
    if tracking:
        from flow.archive.watch import remember_tracking
        remember_tracking(tracking)


def install(verify):
    from sync import bootstrap, doctor
    if not verify:
        bootstrap()
    doctor()


def main(action, *args):
    if action in ("install", "doctor"):
        install(action == "doctor")
    elif action in ("pre-commit", "pre-merge-commit"):
        branch = value("branch", "--show-current")
        check_branch(branch)
        # During a main sync, compare the candidate to the incoming main tree.
        # Otherwise an unrelated change from main looks like a scope violation.
        revisions = ["--cached"]
        if action == "pre-merge-commit" or exists("MERGE_HEAD"):
            upstream = "refs/remotes/origin/main"
            require(exists(upstream), "请先获取 origin/main")
            if exists("MERGE_HEAD"):
                require(value("rev-parse", "MERGE_HEAD") == value("rev-parse", upstream),
                        "任务分支仅允许同步 origin/main")
            revisions.append(upstream)
        paths = check_diff(branch, *revisions)
        import source_size
        if any(map(source_size.group, paths)):
            source_size.check(revisions[1] if len(revisions) > 1 else "HEAD", "")
        from lifecycle import staged
        staged(branch, paths)
        from backend import check, relevant as backend_path
        if any(map(backend_path, paths)):
            check("", base=revisions[1] if len(revisions) > 1 else "HEAD")
        if any(p.startswith((api.ROOT, api.SOURCE + "/")) for p in paths):
            api.check("", api.BRANCHES.get(fixed_branch(branch)))
    elif action == "commit-msg":
        path = Path(args[0])
        message = path.read_text()
        subject = message.split("\n", 1)[0]
        if not (exists("MERGE_HEAD") and subject.startswith("Merge ")):
            check_subject(subject)
        branch = value("branch", "--show-current")
        path.write_text(commit_message(message, number(branch), append=True))
    elif action == "pre-push":
        from sync import check_push_policy
        check_push_policy()
        check_push(*args)
    elif action == "reference-transaction":
        check_refs(args[0])
    elif action == "range":
        check_range(*args)
    else:
        raise SystemExit("usage: guard.py install | doctor | range BRANCH BASE HEAD")


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except subprocess.CalledProcessError as exc:
        if exc.output:
            sys.stderr.buffer.write(exc.output)
        sys.exit(exc.returncode)
