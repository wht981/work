"""Branch-owned task records with optional offline preparation."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import sys

from issues import association, claim, number
import api_domains as api
from guard import SCOPES, fixed_branch, ancestor, check_branch, exists, git, require, value

ROOT = "engineering/tasks/"
POLICY = ("engineering/LIFECYCLE.md", "engineering/MODULES.md", "engineering/modules/", "engineering/KIMI.md", "engineering/API-IMPLEMENTATION.md", "engineering/ISSUES.md",
          "engineering/API-DESIGN.md", "engineering/BACKEND-PLAN.md", "engineering/COLLABORATION.md", "engineering/STAGES.md", "AGENTS.md", ".codex/", "engineering/SYNC.md", ".github/", "tools/git_guard/", "engineering/GIT.md",
          "engineering/OWNERSHIP.md", "engineering/QUALITY.md", "engineering/REVIEW.md",
          "engineering/RELEASE.md", "engineering/QUIET.md", "tools/quiet/")
CONTRACTS = ("contracts/", "shared/contracts/", "engineering/ARCHITECTURE.md")
MIGRATIONS = ("core/migrations/", "migrations/")
SHA = re.compile("[0-9a-f]{40}")


def record(branch):
    return ROOT + branch + ".json"


def covers(scope, path):
    return path.startswith(scope) if scope.endswith("/") else scope == path


def text(data, key):
    result = data.get(key)
    require(isinstance(result, str) and result.strip() and result.strip().lower()
            not in {"todo", "tbd", "待填", "...", "待补充"}, f"请填写任务字段 {key}")
    return result.strip()


def schema(data, branch, ready=False, archived=False):
    require(isinstance(data, dict) and data.get("branch") == branch, "任务分支不匹配")
    if not archived or "issue" in data:
        association(data, branch)
    for name in ("owner", "goal", "acceptance", "base"):
        text(data, name)
    # The planning PR for #26 predates the fixed implementation scope.
    legacy = archived and branch == "docs/26-pool-plan"
    fixed = fixed_branch(branch) if "issue" in data and not legacy else branch
    scopes = data.get("scope")
    require(isinstance(scopes, list) and scopes, "需要明确的文件或目录范围")
    for s in scopes:
        require(isinstance(s, str) and all(p not in ("", ".", "..", ".git")
                for p in s.removesuffix("/").split("/")) and not re.search(r'[\\*?\[\]\x00-\x1f]', s)
                and not covers(s, ROOT) and not s.startswith(ROOT), f"无效范围 {s!r}")
        if covers(s.casefold(), api.ROOT) or s.casefold().startswith(api.ROOT) or s.casefold() == api.ROOT.rstrip("/"):
            require(fixed in api.BRANCHES, "领域设计范围需对应工单")
        if fixed in SCOPES:
            require(any(covers(p, s) for p in SCOPES[fixed]), f"超出固定分工 {s}")
    deps = data.get("depends")
    require(isinstance(deps, list) and all(isinstance(d, str) and SHA.fullmatch(d)
            for d in deps + [data["base"]]), "基线和依赖必须是完整提交 SHA")
    require(data.get("status") in ("active", "ready"), "任务状态无效")
    from conversation import assignment
    assignment(data)
    from bot_project import check_rework_claim
    check_rework_claim(data)
    if ready:
        require(data["status"] == "ready", "交付前运行 finish 补齐交接")
    if data["status"] == "ready":
        for key in ("evidence", "risks", "next"):
            text(data, key)


def decode(raw):
    try:
        return json.loads(raw)
    except (ValueError, TypeError) as error:
        raise SystemExit(f"任务记录无法解析 {error}") from error


def load_record(branch, rev):
    path = record(branch)
    ref = f"{rev}:{path}"
    require(exists(ref), f"缺少 {path}，先运行 lifecycle.py start 并暂存任务记录")
    data = decode(git("show", ref))
    schema(data, branch)
    return data


def rework_scope(data):
    from continuity import rework_scope as continuity_paths
    from bot_project import rework_scope as bot_paths
    return bot_paths(continuity_paths(data))


def active(*, inventory=False):
    for entry in git("worktree", "list", "--porcelain", "-z").split(b"\0\0"):
        info = dict(os.fsdecode(item).partition(" ")[::2] for item in entry.split(b"\0") if item)
        branch = info.get("branch", "").removeprefix("refs/heads/")
        if not branch or branch == "main":
            continue
        path = Path(info["worktree"]) / record(branch)
        if not path.is_file():
            continue
        raw = path.read_bytes()
        data = decode(raw)
        merged = "refs/heads/main:" + record(branch)
        if exists(merged) and git("show", merged) == raw:
            continue
        # Preflight and claim must see the same reserved paths during rework.
        # Only the listing shows the unchanged on-disk task. Delivery reads
        # the actual file separately and still requires its new scope and ticket.
        reserved = rework_scope(data)
        schema(reserved, branch)
        yield data if inventory else reserved


def no_overlap(data, items):
    for other in items:
        other = rework_scope(other)
        if other["branch"] == data["branch"]:
            continue
        if data.get("issue"):
            require(data["issue"] != other.get("issue"), f"同一工单已由 {other['branch']} 领取")
        for a in data["scope"]:
            for b in other["scope"]:
                a1, b1 = a.casefold(), b.casefold()
                require(not (covers(a1, b1) or covers(b1, a1) or a1.rstrip("/") == b1.rstrip("/")),
                        f"范围冲突 {a} 与 {other['branch']} 的 {b}，请缩小范围或协调交接")


def dependencies(data, base, head, *, starting=False):
    from bot_project import LINES, baseline as require_previous
    from conversation import strict_lines
    if starting and data.get("issue") in strict_lines():
        require(data["base"] == value("rev-parse", base), "批次任务须从最新 main 领取")
    import client_wave
    if data.get("issue") in client_wave.LINES:
        client_wave.baseline(data["base"])
    if data.get("issue") in LINES:
        require_previous(data["base"])
    require(ancestor(data["base"], base) and ancestor(data["base"], head),
            "任务基线须同时属于主线和任务历史")
    for dep in data["depends"]:
        require(ancestor(dep, data["base"]), f"依赖尚未进入任务基线 {dep}")


def enforce(data, paths, final):
    for p in paths:
        if p == record(data["branch"]):
            continue
        require(not p.startswith(ROOT) and any(covers(s, p) for s in data["scope"]),
                f"任务越界 {p}")
    if any(any(covers(s, p) for s in POLICY) for p in paths):
        require(data["branch"].startswith(("ci/", "chore/", "integration/")),
                "保护规则只允许在专门的集成、维护或 CI 分支修改")
        text(data, "authorization")
    if not final:
        return
    schema(data, data["branch"], True)
    if any(any(covers(s, p) for s in CONTRACTS) for p in paths):
        text(data, "compatibility")
        require(any(re.fullmatch(r"engineering/decisions/\d{4}-[a-z0-9-]+\.md", p)
                    for p in paths), "公共契约变更需附 ADR")
    if any(p.startswith(MIGRATIONS) for p in paths):
        text(data, "rollback")
        text(data, "migration_test")
        require(any("test" in p.lower().split("/") or "tests" in p.lower().split("/")
                    or re.search(r"(^|/|\.)test[_.]", p) for p in paths), "迁移必须附升级与恢复测试")


def staged(branch, paths):
    data = load_record(branch, "")
    from relay import check_writer
    check_writer(data)
    dependencies(data, "refs/heads/main" if exists("refs/heads/main") else "origin/main", "HEAD")
    no_overlap(data, active())
    enforce(data, paths, False)
    if feature_task(data):
        from flow.features.delivery import check
        check(data, data["base"])


def feature_task(data):
    return data["branch"].startswith("feature/") or any(k.startswith("feature_") for k in data)


def validate(branch, base, head, changes):
    data = load_record(branch, head)
    dependencies(data, base, head)
    require(not exists(f"{base}:{record(branch)}"), "此任务已合入，请用新分支领取后续工作")
    enforce(data, changes, True)
    if feature_task(data):
        from flow.features.delivery import verify
        verify(data, value("merge-base", base, head), head)
    from evolution import enforce as check_boundaries
    check_boundaries(data, value("merge-base", base, head), head)
    # A test or ADR added and then removed cannot satisfy a delivery requirement.
    final_paths = git("diff", "--no-renames", "--name-only", "--diff-filter=ACMT", "-z",
                      value("merge-base", base, head), head).split(b"\0")
    enforce(data, [os.fsdecode(p) for p in final_paths if p], True)
    for p in changes:
        if p.startswith(("engineering/decisions/", *MIGRATIONS)) and p != "engineering/decisions/README.md":
            require(not exists(f"{base}:{p}") and exists(f"{head}:{p}"),
                    f"决策和已发布迁移只能追加，请保留 {p}")
    return data


def save(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(f".{os.getpid()}.tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n")
    tmp.replace(path)


def main():
    extensions = ("inventory", "backup", "queue", "archive", "features", "launch")
    if sys.argv[1:2] and sys.argv[1] in extensions:
        import importlib
        require(not value("rev-parse", "--show-prefix"), "请在工作树根目录执行")
        module = "flow." + sys.argv[1]
        try:
            tool = importlib.import_module(module)
        except ModuleNotFoundError as exc:
            if exc.name != module:
                raise
            raise SystemExit("此版本尚未接入 " + sys.argv[1] + "，请核对主线，不执行操作") from exc
        raise SystemExit(tool.command(sys.argv[2:]))
    if sys.argv[1:2] == ["permit"]:
        from flow.permit import command
        return command(sys.argv[2:])
    parser = argparse.ArgumentParser(epilog="扩展命令按合入版本提供，分别用 --help 查询 " + " ".join(extensions))
    sub = parser.add_subparsers(dest="cmd", required=True)
    listing = sub.add_parser("list")
    listing.add_argument("--brief", action="store_true")
    listing.add_argument("--scope", action="append", default=[])
    listing.add_argument("--issue", type=int)
    listing.add_argument("--guide", nargs="?", const="auto",
                         choices=("auto", "backend", "policy", "review", "design", "release"))
    sub.add_parser("benchmark")
    ev = sub.add_parser("evidence")
    ev.add_argument("--online", action="store_true")
    ev.add_argument("--previous", help="同步前完整 SHA")
    ev.add_argument("--json", action="store_true")
    sub.add_parser("check").add_argument("name", choices=("policy", "backend", "quality", "lint", "records"))
    start = sub.add_parser("start")
    for name in ("owner", "goal", "acceptance"):
        start.add_argument("--" + name, required=True)
    start.add_argument("--scope", action="append")
    start.add_argument("--depends", action="append", default=[])
    start.add_argument("--authorization")
    start.add_argument("--feature-plan", help="产品功能的 plan --dispatch 分工回执")
    start.add_argument("--offline", action="store_true", help="仅本地准备，联网领取后才能送审")
    finish = sub.add_parser("finish")
    for name in ("evidence", "risks", "next"):
        finish.add_argument("--" + name, required=True)
    finish.add_argument("--boundary", action="append", help="每个变更域一次，例如 'chat=保留 草稿版本仍由同一入口处理，重放测试通过'")
    finish.add_argument("--feature-check", help="产品功能编号=复验文件 | 复跑步骤和实际结果")
    for name in ("rollback", "migration-test", "compatibility"):
        finish.add_argument("--" + name)
    args = vars(parser.parse_args())
    cmd = args.pop("cmd")
    offline = args.pop("offline", False)
    require(not value("rev-parse", "--show-prefix"), "请在工作树根目录执行")
    if cmd == "benchmark":
        from flow.benchmark import measure
        print(json.dumps(measure(), ensure_ascii=False))
        return
    if cmd in ("evidence", "check") or (cmd == "finish" and args["evidence"] == "auto"):
        from flow.evidence import collect, display, measure, summary
        if cmd == "check":
            raise SystemExit(measure(args["name"]))
        if cmd == "evidence":
            result = collect(args["online"], args["previous"])
            print(json.dumps(result, ensure_ascii=False)) if args["json"] else display(result)
            return
        args["evidence"] = "交接前观测，提交后重跑 lifecycle evidence。\n" + summary(collect())
    common = Path(value("rev-parse", "--git-common-dir"))
    with (common / "work-task.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if cmd == "list":
            from flow.brief import listing
            listing(args, list(active(inventory=True)))
            return
        branch = value("branch", "--show-current")
        check_branch(branch)
        path = Path(record(branch))
        if cmd == "start":
            require(not path.exists(), "已有任务，请读取记录后接续，勿覆盖")
            args["scope"] = args["scope"] or list(SCOPES.get(fixed_branch(branch), ()))
            data = dict(branch=branch, issue=number(branch), status="active", base=value("rev-parse", "HEAD"))
        else:
            require(path.is_file(), "先领取任务")
            data = decode(path.read_bytes())
            data["status"] = "ready"
            data.pop("boundary", None)
            data.pop("feature_check", None)
            data.pop("feature_impact", None)
            if fixed_branch(branch) in api.BRANCHES:
                api.check(required=api.BRANCHES[fixed_branch(branch)], peers=True)
        data.update({k: v for k, v in args.items() if v is not None})
        schema(data, branch)
        dependencies(data, "refs/heads/main" if exists("refs/heads/main") else "origin/main",
                     "HEAD", starting=cmd == "start")
        no_overlap(data, active())
        if cmd == "start":
            from relay import check_registration
            from flow import launch
            launch.check(data["issue"], data)
            from bot_project import require_bound
            require_bound(data["issue"], data)
            import client_wave
            client_wave.require_bound(data["issue"], data)
            check_registration(data)
            if feature_task(data):
                from flow.features.delivery import check
                check(data, "refs/heads/main", starting=True)
        else:
            from relay import check_writer
            check_writer(data)
            from evolution import enforce as check_boundaries
            upstream = "origin/main" if exists("refs/remotes/origin/main") else "refs/heads/main"
            check_boundaries(data, value("merge-base", upstream, "HEAD"), None)
            if feature_task(data):
                from flow.features.delivery import verify
                verify(data, value("merge-base", upstream, "HEAD"))
        if cmd == "start" and not offline:
            claim(data["issue"], data)
        save(path, data)
        print(path)
        from relay import register, prompt
        if cmd == "start":
            register(data)
            if not offline:
                launch.consumed(data)
        notice = prompt()
        if notice:
            print(notice)


if __name__ == "__main__":
    main()
