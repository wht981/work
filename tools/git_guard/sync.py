"""A repo-local, versioned entry point shared by all linked worktrees."""
from contextlib import redirect_stdout
import io
import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from guard import ancestor, exists, git, require, value

HOOKS = ("pre-commit", "pre-merge-commit", "commit-msg", "pre-push", "reference-transaction")
ALIAS = '!python3 -EsB "$(git rev-parse --git-common-dir)/work-policy/current/tools/git_guard/sync.py"'
TOOLS = {"guard": "git_guard/guard.py", "lifecycle": "git_guard/lifecycle.py",
         "quality": "git_guard/quality.py", "issues": "git_guard/issues.py",
         "quiet": "quiet/run.py", "ego": "quiet/ego.py"}
DOCS = ("AGENTS.md", "engineering/SYNC.md", "engineering/QUALITY.md", "engineering/GIT.md",
        "engineering/OWNERSHIP.md", "engineering/ISSUES.md", "engineering/QUIET.md",
        "engineering/REVIEW.md", "engineering/RELEASE.md", "engineering/FIRST-WAVE.md")
SUPPORT = ("README.md", "design/", "engineering/", ".codex/hooks.json",
           ".github/main-ruleset.json", ".github/workflows/git-policy.yml")
DEPENDENCIES = ("git_guard/quiet.py", "git_guard/sync.py", "git_guard/review.py",
                "git_guard/quiet-cases.json", "git_guard/test_guard.py", "git_guard/test_quiet.py",
                "git_guard/test_lifecycle.py", "git_guard/test_issues.py", "quiet/runtime.test.cjs",
                "quiet/electron.cjs", "quiet/probe.cjs", "quiet/web.cjs")
OBSERVED = "refs/work/observed-main"
REMOTE = "refs/remotes/origin/main"
MAIN = "refs/heads/main"


def config(key):
    return subprocess.run(["git", "config", "--get", key], capture_output=True,
                          text=True, check=False).stdout.strip()


def common():
    return Path(value("rev-parse", "--git-common-dir")).resolve()


def origin_id():
    return hashlib.sha256(git("remote", "get-url", "origin")).hexdigest()


def wrappers():
    base = '"$(dirname "$0")/../current/tools/git_guard/'
    return {hook: f'#!/bin/sh\nexec python3 -EsB {base}guard.py" {hook} "$@"\n'.encode()
            for hook in HOOKS}


def blobs(sha):
    # Materialize regular blobs only. Never load worktree files, symlinks or tar filters.
    entries = {}
    for item in git("ls-tree", "-rz", sha, "--", *SUPPORT, "AGENTS.md", "tools/git_guard/", "tools/quiet/").split(b"\0"):
        if item:
            info, raw = item.split(b"\t", 1)
            mode, kind, oid = info.split()
            path = raw.decode()
            if path.startswith(("engineering/", "design/")):
                if not path.endswith(".md") or path.startswith("engineering/p0/"):
                    continue
            require(mode in (b"100644", b"100755") and kind == b"blob" and
                    not path.startswith("/") and ".." not in path.split("/"), f"非普通文件 {path}")
            entries[path] = oid
    needed = {*DOCS, *("tools/" + f for f in (*TOOLS.values(), *DEPENDENCIES))}
    require(needed <= entries.keys(), "主线规范或工具不完整")
    content = subprocess.check_output(["git", "cat-file", "--batch"],
                                      input=b"\n".join(entries.values()) + b"\n")
    result = {}
    offset = 0
    for name, oid in entries.items():
        end = content.index(b"\n", offset)
        actual, kind, size = content[offset:end].split()
        require(actual == oid and kind == b"blob", "主线对象异常")
        offset = end + 1
        result[name] = content[offset:offset + int(size)]
        offset += int(size) + 1
    return result


def verify(root, files):
    require(root.is_dir() and not root.is_symlink(), "主线快照目录异常")
    paths = list(root.rglob("*"))
    require(not any(p.is_symlink() for p in paths) and
            {p.relative_to(root).as_posix() for p in paths if not p.is_dir()} == files.keys(),
            "主线快照含缺失或意外文件")
    for path, expected in files.items():
        require((root / path).read_bytes() == expected, f"主线快照内容不符 {path}")


def current(store):
    link = store / "current"
    require(link.is_symlink(), "请在已核对的 main 运行 python3 tools/git_guard/guard.py install")
    sha = os.readlink(link)
    require(len(sha) in (40, 64) and all(c in "0123456789abcdef" for c in sha), "主线快照指向异常")
    return sha


def publish(store, sha):
    # Lock around publication, not network access. A slow session cannot roll back a newer one.
    with (store / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if (store / "current").is_symlink():
            old = current(store)
            require(ancestor(old, sha), "拒绝降级或分叉的主线规范")
        require(ancestor(value("rev-parse", MAIN), sha), "本地主线与远端分叉，保留旧规范")
        tracked = value("rev-parse", REMOTE)
        require(ancestor(tracked, sha), "拒绝降级或分叉的远端主线")
        root = store / sha
        files = blobs(sha)
        if not root.exists():
            with tempfile.TemporaryDirectory(dir=store) as tmp:
                stage = Path(tmp) / "snapshot"
                for name, data in files.items():
                    path = stage / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_bytes(data)
                verify(stage, files)
                stage.rename(root)
        else:
            verify(root, files)
        if tracked != sha:
            git("update-ref", REMOTE, sha, tracked)
        link = store / f".next-{os.getpid()}"
        link.symlink_to(sha)
        link.replace(store / "current")
    return root


def bootstrap():
    sha = value("rev-parse", MAIN)
    require(value("symbolic-ref", "--short", "HEAD") == "main" and sha == value("rev-parse", REMOTE),
            "仅允许从已同步的 main 安装，任务分支使用 git work sync")
    target = common() / "work-policy" / "hooks"
    store = common() / "work-policy"
    previous = config("core.hooksPath")
    legacy = common() / "work-hooks"
    if previous == str(legacy):
        for hook in HOOKS:
            expected = f'#!/bin/sh\nexec python3 "$(dirname "$0")/guard.py" {hook} "$@"\n'
            require((legacy / hook).read_text() == expected, "旧 Hook 被修改，请先人工核对")
    else:
        require(not previous or previous == str(target), "已有其他 hooksPath，请先人工核对")
    require(config("alias.work") in ("", ALIAS), "已有其他 git work 别名，拒绝覆盖")
    if not previous:
        require(not any((common() / "hooks" / h).exists() for h in HOOKS), "已有 Git Hooks，请先核对")
    store.mkdir(exist_ok=True)
    pin = store / "origin"
    if pin.exists():
        require(pin.read_text() == origin_id(), "origin 已改变，拒绝自动切换信任源")
    else:
        pin.write_text(origin_id())
    publish(store, sha)
    target.mkdir(exist_ok=True)
    for name, data in wrappers().items():
        tmp = target / f".{name}.{os.getpid()}"
        tmp.write_bytes(data)
        tmp.chmod(0o755)
        tmp.replace(target / name)
    git("config", "--local", "alias.work", ALIAS)
    git("config", "--local", "core.hooksPath", str(target))


def doctor():
    target = common() / "work-policy" / "hooks"
    store = common() / "work-policy"
    sha = current(store)
    require(config("core.hooksPath") == str(target) and config("alias.work") == ALIAS,
            "Git Hooks 或 git work 未启用")
    require((store / "origin").read_text() == origin_id(), "origin 地址与安装时不符")
    for name, data in wrappers().items():
        path = target / name
        require(path.is_file() and not path.is_symlink() and os.access(path, os.X_OK)
                and path.read_bytes() == data, f"共享 Hook 不匹配 {name}")
    verify(store / sha, blobs(sha))
    require(sha == value("rev-parse", REMOTE), "主线版本已变化，请运行 git work sync")
    print("Work Git hooks OK:", sha, target)


def observe(store):
    # Overlapping prompts share the fetch they waited for. Later prompts always
    # fetch again. Never let two fetches race to write the observation ref.
    with (store / "fetch.lock").open("a+b", buffering=0) as lock:
        def generation():
            lock.seek(0)
            return lock.read()
        before = generation()
        fcntl.flock(lock, fcntl.LOCK_EX)
        result = generation()
        if not result or result == before:
            try:
                subprocess.run(["git", "fetch", "--quiet", "--no-tags", "--no-write-fetch-head",
                                "--no-recurse-submodules", "--refmap=", "origin", f"+{MAIN}:{OBSERVED}"],
                               env=dict(os.environ, GIT_TERMINAL_PROMPT="0", GCM_INTERACTIVE="never"),
                               timeout=10, check=True, stdin=subprocess.DEVNULL, stderr=subprocess.PIPE)
                result = b"ok"
            except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
                result = b"offline"
            lock.truncate(0)
            lock.write(result + os.urandom(16))
        return value("rev-parse", OBSERVED) if result.startswith(b"ok") else None


def refresh(offline, prompt=False):
    store = common() / "work-policy"
    require((store / "origin").read_text() == origin_id(), "origin 地址与安装时不符")
    sha = None if offline else observe(store)
    offline = sha is None
    if offline:
        sha = current(store)
        print("离线快照，未确认 GitHub 最新版本。联网后重跑 git work sync。", file=sys.stderr)
        require(value("rev-parse", REMOTE) == sha and
                (not exists(OBSERVED) or value("rev-parse", OBSERVED) == sha),
                "已观察到其他主线版本，请联网核对，拒绝降级")
    root = publish(store, sha)
    doctor()
    text = f"规范目录 {root}\n" + (root / "AGENTS.md").read_text()
    if prompt and not offline:
        return "本轮已由 Work 钩子完成 git work sync。\n" + text
    if prompt:
        return "本轮使用离线快照，未确认 GitHub 最新版本。\n" + text
    print(text)


def main(action="sync", *args):
    store = common() / "work-policy"
    if action == "sync":
        require(args in ((), ("--offline",)), "git work sync [--offline]")
        refresh(bool(args))
        return
    if action == "prompt":
        # Never read the submitted text or pass the hook input to a child.
        with redirect_stdout(io.StringIO()):
            try:
                context = refresh(False, prompt=True)
            except (OSError, subprocess.CalledProcessError, SystemExit, ValueError):
                context = "Work 主线同步失败。先运行 git work sync 排查，保留已有保护，不要从任务分支重装。"
        print(json.dumps({"hookSpecificOutput": {"hookEventName": "UserPromptSubmit",
                                                "additionalContext": context}}, ensure_ascii=False))
        return
    sha = current(store)
    root = store / sha
    if action == "doctor":
        doctor()
        return
    require(sha == value("rev-parse", REMOTE), "主线版本已变化，请运行 git work sync")
    if action == "test":
        require(not args, "用 git work test 运行主线规则测试")
        env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1")
        subprocess.run([sys.executable, "-B", "-m", "unittest", "discover", "-s",
                        str(root / "tools/git_guard"), "-v"], env=env, check=True)
        subprocess.run(["node", "--test", str(root / "tools/quiet/runtime.test.cjs")], check=True)
        doctor()
        return
    if action == "root":
        print(root)
        return
    require(action in TOOLS, "git work sync | doctor | root | test | " + " | ".join(TOOLS))
    require(action != "guard" or args[:1] != ("install",), "仅从已核对的 main 安装")
    os.execv(sys.executable, [sys.executable, "-EsB", str(root / "tools" / TOOLS[action]), *args])


if __name__ == "__main__":
    main(*sys.argv[1:])
