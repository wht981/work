"""Check documentation, app entry points, decisions, debt and release records."""
import json
from pathlib import Path
import re
import subprocess
import sys
from urllib.parse import unquote

from guard import exists, git, require, value
from lifecycle import SHA, decode, schema, text
from quiet import check_text, isolated, relevant


def validate_release(data):
    version = text(data, "version")
    require(re.fullmatch(r"(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)", version),
            "版本应为 MAJOR.MINOR.PATCH")
    require(SHA.fullmatch(text(data, "commit")), "发布记录需要完整 SHA")
    for key in ("changes", "checks", "artifact", "migration", "rollback", "smoke", "owner"):
        text(data, key)


def validate_package(pkg):
    scripts = pkg.get("scripts", {})
    for name in ("lint", "typecheck", "test", "build"):
        require(isinstance(scripts.get(name), str) and scripts[name].strip()
                and scripts[name].strip() not in ("true", "exit 0"), f"缺少有效 npm run {name}")


def check_policy_files(files):
    from sync import DOCS, common
    root = Path(__file__).resolve().parents[2]
    shared = root.parent == common() / "work-policy"
    for name in (*DOCS, ".codex/hooks.json"):
        path = Path(name)
        # A shared, newer policy can name a document absent from the task's
        # original HEAD. Never hide deletions or excuse missing candidate docs.
        if (shared and name in DOCS and path not in files and not exists("HEAD:" + name)
                and (root / name).is_file()):
            continue
        require(path in files and path.is_file() and not path.is_symlink(), f"缺少规范入口 {name}")


def check():
    from backend import check as check_backend
    check_backend()
    from api_domains import check as check_api
    check_api()
    files = [Path(p.decode()) for p in git("ls-files", "-z").split(b"\0") if p]
    if Path("tools/git_guard/sync.py") in files:
        check_policy_files(files)
        groups = json.loads(Path(".codex/hooks.json").read_text())["hooks"]["UserPromptSubmit"]
        require(any(h.get("type") == "command" and h.get("command") == "git work prompt"
                    for group in groups for h in group["hooks"]), "缺少逐轮同步入口")
        require("git work sync" in Path("AGENTS.md").read_text(), "缺少无钩子时的同步指引")
    numbers = set()
    for p in files:
        name = p.as_posix()
        if relevant(name):
            require(not p.is_symlink(), f"检查脚本不能是符号链接 {p}")
            check_text(name, p.read_text())
        if name.startswith("engineering/tasks/") and p.suffix == ".json":
            schema(decode(p.read_bytes()), name[len("engineering/tasks/"):-5], archived=True)
        if name.startswith("engineering/decisions/") and p.name != "README.md":
            require(re.fullmatch(r"\d{4}-[a-z0-9-]+\.md", p.name) and p.name[:4] not in numbers,
                    f"ADR 编号重叠或文件名错误 {p}")
            numbers.add(p.name[:4])
            require(p.read_text().startswith("# ") and len(p.read_text().strip()) > 40,
                    f"ADR 缺少标题或决策说明 {p}")
        if name.startswith("engineering/releases/") and p.suffix == ".json":
            data = decode(p.read_bytes())
            validate_release(data)
            require(p.stem == data["version"], f"版本与文件名不符 {p}")
            git("merge-base", "--is-ancestor", data["commit"], "HEAD")
        if name.startswith("engineering/debt/") and p.suffix == ".json":
            debt = decode(p.read_bytes())
            for k in ("owner", "impact", "trigger", "exit", "status"):
                text(debt, k)
            require(debt["status"] in ("open", "resolved"), f"无效债务状态 {p}")
            if debt["status"] == "resolved":
                text(debt, "evidence")
        if p.suffix != ".md" or name.startswith("engineering/p0/"):
            continue
        inside = False
        for line in p.read_text().splitlines():
            if line.strip().startswith(("```", "~~~")):
                inside = not inside
            if inside:
                continue
            for url in re.findall(r'\]\(([^ )]+)', line):
                target = unquote(url.split("#", 1)[0])
                if target and not re.match(r"^[a-zA-Z]+:", target):
                    require((p.parent / target).is_file() or (p.parent / target).is_dir(),
                            f"失效本地链接 {p} → {target}")
        require(not inside, f"未闭合代码块 {p}")
    if Path("package.json").is_file():
        validate_package(json.loads(Path("package.json").read_text()))
        require(Path("package-lock.json").is_file(), "根工程需提交 npm 锁文件或先调整工程检查")
        if "--app" in sys.argv:
            for cmd in (["npm", "ci"], *[["npm", "run", name] for name in
                                        ("lint", "typecheck", "test", "build")]):
                with isolated() as env:
                    subprocess.run(cmd, check=True, env=env)
            from conversation import run as check_conversation
            with isolated() as env:
                check_conversation(env=env)
            from continuity import run as check_continuity
            with isolated() as env:
                check_continuity(env=env)
            from bot_project import run as check_bot_project
            with isolated() as env:
                check_bot_project(env=env)
            from client_wave import run as check_wave
            with isolated() as env:
                check_wave(env=env)
    else:
        print("根工程尚未创建，应用检查未运行")
    print("文档、任务、决策和发布记录检查通过")


if __name__ == "__main__":
    check()
