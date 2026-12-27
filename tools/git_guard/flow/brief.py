"""Small task index with full details on overlap. No changes to claim authority."""
import json
import os

from pathlib import PurePosixPath

from guard import git, value, require
from .risk import ROOT, classify, paths


def overlap(a, b):
    return intersects(normalize(a), normalize(b))


def intersects(a, b):
    return a == b or a.startswith(b + "/") or b.startswith(a + "/") or "." in (a, b)


def normalize(path):
    require(path and not path.startswith("/") and ".." not in path.split("/") and path.isprintable()
            and not any(c in path for c in "*?[]\\"),
            "请使用无通配符的仓库相对路径，歧义时用 list 查看全部记录")
    return literal(path)


def literal(path):
    """Git already delimited these names with NUL. Never treat them as patterns or claims."""
    return str(PurePosixPath(path)).casefold()


def index(scopes):
    root = os.path.commonpath([s.rstrip("/") for s in scopes]) if scopes else ""
    if len(scopes) == 1:
        return scopes[0]
    if not root:
        root = ",".join(sorted({s.split("/")[0] for s in scopes}))
    return f"{root} ×{len(scopes)}"


def render(rows, branch="", scopes=(), issue=None, changed=()):
    requested = [normalize(s) for s in scopes] + [literal(s) for s in changed]
    for row in rows:
        if row["branch"] == branch:
            requested.extend(normalize(s) for s in row["scope"])
    lines = ["工单 状态 分支 归属 范围索引 · list --issue 编号 查看全文"]
    for row in rows:
        here = row["branch"] == branch
        hit = any(intersects(a, normalize(b)) for a in requested for b in row["scope"])
        peer = any(other["branch"] != row["branch"] and
                   (other["issue"] == row["issue"] or any(overlap(a, b) for a in other["scope"]
                                                          for b in row["scope"])) for other in rows)
        if row["issue"] == issue or peer or (hit and (not here or scopes)):
            lines.append("展开 " + json.dumps(row, ensure_ascii=False))
        else:
            lines.append(f'#{row["issue"]} {row["status"]} {row["branch"]} '
                         f'{json.dumps(row["owner"], ensure_ascii=False)} {index(row["scope"])}')
    if issue is not None and not any(r["issue"] == issue for r in rows):
        lines.append(f"#{issue} 不在活跃记录内，另查工单和已合入任务。")
    return "\n".join(lines)


def guide(kind, scopes, changed=()):
    """Keep links and required constraints. Never truncate a risk notice."""
    sections = {
        "普通": "ISSUES.md / GIT.md / OWNERSHIP.md / QUALITY.md · 领取核对、独占范围、测试与交付",
        "backend": "BACKEND-PLAN.md / ARCHITECTURE.md / MODULES.md · backend context 定位，backend、lint、边界演练",
        "review": "REVIEW.md / REHEARSAL.md · 按实际 HEAD 隔离复跑，共同场景固定顺序预演",
        "policy": "SYNC.md / REVIEW.md · 保护规则须本人明确授权，主线工具审查，失败退回完整验证",
        "design": "API-DESIGN.md · 详细设计先 api，交接 api --peers，未测列明",
        "release": "RELEASE.md · 发布和回滚单独授权，先核目标、备份和恢复",
    }
    kinds = ["普通"]
    if kind != "auto":
        kinds.append(kind)
    for p in [normalize(s) for s in scopes] + [literal(s) for s in changed]:
        if p == ".":
            kinds.extend(sections)
        if (p + "/").startswith(("core/", "ui/", "adapters/", "app/", "contracts/", "runtime/", "cargo", "package")):
            kinds.append("backend")
        if (p + "/").startswith("design/api/"):
            kinds.append("design")
        if classify({p: ""})["level"] == "L3":
            kinds.extend(("policy", "review"))
        if p.startswith(("release", "engineering/releases/")):
            kinds.append("release")
    if not scopes and not changed and kind == "auto":
        kinds = list(sections)
    return "\n".join([
        f"规范根 {ROOT}，完整入口 AGENTS.md。以下相对 engineering/，按实际变化追加适用条款。",
        *(sections[k] for k in dict.fromkeys(kinds)),
        "COLLABORATION.md · 查 inbox，复验由原方按新 SHA 签回。QUIET.md · 静默隔离。"
        "证据不明按严格流程。独立审查、反馈、本人授权与 CI 缺一不放行。"
    ])


def listing(args, rows):
    if not (args["brief"] or args["scope"] or args["issue"] or args["guide"]):
        for task in rows:
            print(json.dumps(task, ensure_ascii=False))
        return
    branch = value("branch", "--show-current")
    from lifecycle import record
    inputs = paths("HEAD")
    inputs.extend(os.fsdecode(p) for p in git("ls-files", "-oz", "--exclude-standard").split(b"\0") if p)
    inputs = [p for p in inputs if p != record(branch)]
    print(render(rows, branch, args["scope"], args["issue"], inputs))
    if args["guide"]:
        own = [p for r in rows if r["branch"] == branch for p in r["scope"]]
        scopes = list(args["scope"]) + own
        print(guide(args["guide"], scopes, inputs))
        from .features import hint
        issues = [r["issue"] for r in rows if r["branch"] == branch]
        note = hint(scopes, issues + [args["issue"]], changed=inputs)
        if note:
            print(note)
