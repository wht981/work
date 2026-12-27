"""Observe changes, never waive checks. Paths are repository relative."""
import os
import re
from pathlib import Path

from guard import git, value
from lifecycle import CONTRACTS, POLICY, covers, SHA

HIGH = re.compile(r"(?:auth|permission|grant|credential|approv|principal|writer|lease|"
                  r"token|secret|sandbox|capabilit|migrat|schema|dispatch|ledger|"
                  r"writable|canwrite|accessport|\.has\s*\(|\.can[_\s(]|allow(?:ed)?\b|deny|revoke|access[_\s]|privilege|"
                  r"reconnect|recover|transport|spawn|subprocess|process.pool|"
                  r"command::new|real.client|execute|approval|access.control|权限|写权|核销|迁移|真实执行)", re.I)
BOUNDARY = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+(?:async\s+)?(?:fn|struct|trait|type|enum|mod|use|const|static|extern|unsafe|union|macro|[a-z_]+\s*:)|"
                      r"(?:async\s+)?fn\s+[^\n]+;\s*$|export\b|interface\b|class\b|import\b|use\s+(?:crate|super)::)", re.M)
SHARED = ("contracts/", "shared/", "design/api/", "engineering/decisions/", "core/src/compose/",
          "core/src/api/", "core/src/storage/", "app/", "tools/", "runtime/")
ROOT = Path(__file__).resolve().parents[3]


def module(path):
    parts = path.split("/")
    if path.startswith("core/src/") and len(parts) >= 4:
        return "/".join(parts[:3])
    if path.startswith("adapters/") and len(parts) >= 3:
        return "/".join(parts[:2])
    if path.startswith("ui/"):
        return "ui"
    return ""


def classify(changes):
    """Map paths to changed lines. None means no trustworthy content."""
    facts, domains = {}, set()
    for path, lines in changes.items():
        if path.startswith("engineering/tasks/") and path.endswith(".json"):
            continue
        low = path.casefold()
        if lines is None or not path.isprintable() or ".." in path.split("/"):
            level, why = 3, "缺少可信差异"
        elif any(covers(rule.casefold(), low) for rule in POLICY) or low.startswith(
                (".", "adapters/", "runtime/", "app/", "tools/", "core/src/storage/")):
            level, why = 3, "治理、执行或存储边界"
        elif HIGH.search(low) or HIGH.search(lines):
            level, why = 3, "权限、迁移或外部动作"
        elif any(covers(rule.casefold(), low) for rule in CONTRACTS) or low.startswith(SHARED) or low.endswith((".lock", ".toml", "package.json", "package-lock.json")):
            level, why = 2, "契约、依赖或装配"
        elif path.endswith(".md") and (path.startswith(("docs/", "engineering/", "design/"))
                                       or path == "README.md" or module(path)):
            level, why = 0, "文档"
        elif module(path) and low.endswith((".rs", ".ts", ".js", ".css", ".html", ".tsx")):
            domains.add(module(path))
            level, why = (2, "公共入口或依赖") if BOUNDARY.search(lines) else (1, "模块内部")
        else:
            level, why = 3, "未识别范围"
        facts[path] = (level, why)
    rank = max((x[0] for x in facts.values()), default=3)
    if len(domains) > 1:
        rank = max(rank, 2)
    reasons = sorted({why for level, why in facts.values() if level == rank})
    if len(domains) > 1:
        reasons.append("跨模块")
    return {"level": "L" + str(rank), "reasons": reasons or ["无可判定差异"],
            "modules": sorted(domains), "mode": "observe-only"}


def paths(*refs):
    return [os.fsdecode(p) for p in git("diff", "--no-ext-diff", "--no-renames",
                                       "--name-only", "-z", *refs, "--").split(b"\0") if p]


def changes(base, head):
    result = {}
    for path in paths(base, head):
        raw = git("diff", "--no-ext-diff", "--no-textconv", "--no-renames", "-U5",
                  base, head, "--", ":(literal)" + path)
        if b"Binary files " in raw or b" mode " in raw or len(raw) > 2000000:
            # Recognised newly added normal files still have inspectable text.
            raw = raw.replace(b"new file mode 100644\n", b"").replace(b"deleted file mode 100644\n", b"")
            if b"Binary files " in raw or b" mode " in raw or len(raw) > 2000000:
                result[path] = None
                continue
        # Include both sides and nearby declarations. A lone boolean can change
        # permissions and a trait method need not have its own pub qualifier.
        lines = [line[1:] for line in raw.splitlines() if line.startswith((b"+", b"-", b" ", b"@@"))
                 and not line.startswith((b"+++ ", b"--- "))]
        try:
            result[path] = b"\n".join(lines).decode() if lines else None
        except UnicodeError:
            result[path] = None
    return result


def compare(base, head, old):
    """Treat the upstream delta independently of patch equality."""
    if not all(SHA.fullmatch(rev) for rev in (base, head, old)):
        raise ValueError("需要完整 SHA")
    if value("merge-base", old, head) != old:
        raise ValueError("先前版本不在本分支历史中")
    old_base = value("merge-base", old, base)
    new_base = value("merge-base", head, base)
    upstream = changes(old_base, base)
    before = git("diff", "--no-ext-diff", "--binary", "--full-index", old_base, old)
    after = git("diff", "--no-ext-diff", "--binary", "--full-index", new_base, head)
    result = classify(upstream)
    result.update(previous=old, previous_base=old_base, patch_equal=before == after,
                  paths=sorted(upstream), revalidate=True)
    return result


def assess(base, head, previous=None, origin=None):
    delta = changes(value("merge-base", base, head), head)
    result = classify(delta)
    result["paths"] = sorted(delta)
    parents = value("rev-list", "--parents", "-n1", head).split()[1:]
    if not previous and len(parents) > 1:
        previous = parents[0]
    if previous:
        up = compare(base, head, previous)
        result["sync"] = up
        result["level"] = max(result["level"], up["level"])
        result["reasons"].append("同步前后须按新版本复核")
    if origin and origin != base and (not previous or result["sync"]["previous_base"] != origin):
        if value("merge-base", origin, base) != origin or value("merge-base", origin, head) != origin:
            raise ValueError("任务起点与当前历史不符")
        changed = changes(origin, base)
        prior = classify(changed)
        result["upstream"] = dict(prior, paths=sorted(changed), base=origin)
        result["level"] = max(result["level"], prior["level"])
        result["reasons"].append("核对任务起点以来主线变化")
    if value("merge-base", base, head) != base:
        result.update(level="L3", reasons=["尚未同步主线，先核对上游影响"])
    return result
