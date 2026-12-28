"""Verify feature tasks from committed facts. No imports from a task checkout in trusted CI."""
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import subprocess

from guard import exists, git, require, value
from .catalog import AREAS, MAP, parse
from .dispatch import ticket
from .impact import select

RULE = "tools/git_guard/flow/features/dispatch.py"


def enabled(ref):
    return exists(ref + ":" + RULE) and exists(ref + ":design/features/README.md")


def primary(data):
    binding = data.get("feature_plan")
    require(isinstance(binding, str), "新产品功能须先 features plan --dispatch，领取时传 --feature-plan")
    key = binding.partition(":")[0]
    require(re.fullmatch(r"[A-Z]+-[0-9]{3}", key) and key.split("-")[0].lower() in AREAS,
            "功能编号无效")
    require(binding == ticket(data["base"], key, data["issue"], data["scope"]),
            "预检与基线、工单或写入范围不符，请重新预检")
    return key


def cards_at(ref, areas=AREAS):
    cards = {}
    for area in areas:
        path = f"design/features/{area}.md"
        require(exists(ref + ":" + path), f"缺少功能地图 {area}")
        cards.update(parse(area, git("cat-file", "blob", ref + ":" + path).decode()))
    return cards


def check(data, upstream, *, starting=False):
    """Existing work keeps its original base. A new claim cannot start from a stale checkout."""
    if not data["branch"].startswith("feature/"):
        require(not any(k in data for k in ("feature_plan", "feature_check", "feature_impact")),
                "产品功能请用 feature/ 分支")
        return None
    if not enabled(upstream if starting else data["base"]) and "feature_plan" not in data:
        return None
    if starting:
        require(data["base"] == value("rev-parse", upstream), "请从预检的最新 main 领取")
    key = primary(data)
    area = key.partition("-")[0].lower()
    require(key in cards_at(data["base"], [area]), "关联功能在任务基线不存在")
    return key


def paths_since(base, head, scopes):
    from lifecycle import covers
    from ..risk import paths
    changed = paths(base, head) if head else paths(base)
    if not head:
        others = git("ls-files", "-oz", "--exclude-standard").split(b"\0")
        changed.extend(os.fsdecode(p) for p in others if p and any(covers(s, os.fsdecode(p)) for s in scopes))
    return sorted({s for s in changed if not s.startswith("engineering/tasks/")})


def fingerprints(names, head):
    """Use blobs, not timestamps. Deleted paths also participate in the comparison."""
    if head:
        found = {}
        for record in git("ls-tree", "-rz", head).split(b"\0"):
            if not record:
                continue
            meta, name = record.split(b"\t", 1)
            mode, kind, oid = meta.split()
            if os.fsdecode(name) in names:
                require(kind == b"blob" and mode in (b"100644", b"100755"), "功能复验只接受普通文件")
                found[os.fsdecode(name)] = [mode.decode(), oid.decode()]
        return found
    files = []
    for name in sorted(names):
        p = Path.cwd() / name
        require(p.resolve() == p, "复验路径不能经过符号链接")
        if p.exists():
            require(p.is_file(), "功能复验只接受普通文件")
            files.append(name)
    if not files:
        return {}
    values = git("hash-object", "--no-filters", "--", *files).decode().splitlines()
    require(len(files) == len(values), "文件已变化，请重新复验")
    return {f: ["100755" if Path(f).stat().st_mode & 0o100 else "100644", oid]
            for f, oid in zip(files, values)}


def impact(data, base, head=None):
    key = primary(data)
    check_line = data.get("feature_check", "")
    require(isinstance(check_line, str) and check_line.isprintable(), "复验依据需为单行文本")
    declared, _, reason = check_line.partition("=")
    file, sep, result = reason.partition("|")
    file = file.strip()
    require(declared == key and sep and len(result.strip()) >= 8 and
            not result.strip().lower().startswith(("待补", "待测", "todo", "tbd", "实际复跑步骤和结果", "复跑步骤和实际结果")),
            "finish 请补 --feature-check '功能编号=仓库内复验文件 | 复跑步骤和实际结果'")
    require(all(p not in ("", ".", "..", ".git") for p in file.casefold().split("/")) and
            not file.startswith("engineering/tasks/") and "\\" not in file, "无效复验路径")
    cards = cards_at(base)
    require(key in cards, "当前主线已无关联功能，先协调地图变更")
    roots = {k: v["root"] for k, v in json.loads(git("cat-file", "blob", base + ":" + MAP)).items()}
    paths = paths_since(base, head, data["scope"])
    require(paths, "未找到产品功能变化")
    affected = select(cards, changed=paths, roots=roots)
    require(not affected or key in affected or any(p.startswith("ui/") for p in paths),
            "实际变化与主功能的已登记模块不匹配，请核对派工")
    require(file in paths or key in select(cards, changed=[file], roots=roots)
            or any(file.startswith(p) if p.endswith("/") else file == p for p in data["scope"]),
            "复验文件需对应本次变化、主功能模块或领取范围")
    blobs = fingerprints(set(paths) | {file}, head)
    require(file in blobs, "复验文件缺失或未提交")
    candidates = sorted(set(affected) | {key})
    payload = ([(p, blobs.get(p)) for p in paths], file, blobs[file], check_line,
               data["acceptance"], data["evidence"], cards[key])
    return dict(features=candidates, digest=sha256(json.dumps(payload, sort_keys=True).encode()).hexdigest())


def verify(data, base, head=None):
    """Store one compact observation at finish. Recompute from Git objects at push and CI."""
    if not check(data, base):
        if head and data["branch"].startswith("feature/") and enabled(base):
            # Old worktrees retain their pre-rollout records. Backdating a new record is not an exemption.
            from lifecycle import record
            introduced = value("log", "-1", "--first-parent", "--diff-filter=A", "--format=%H",
                               head, "--", record(data["branch"]))
            require(introduced and not enabled(introduced), "新功能记录不可借用旧基线，请先预检")
        return
    try:
        actual = impact(data, base, head)
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
        raise SystemExit(f"无法核对功能依据，请重新复验。{error}") from error
    if head:
        require(actual == data.get("feature_impact"), "功能、变更或复验依据已变化，请复跑并重新 finish")
    else:
        data["feature_impact"] = actual
        print("按路径建议核对", *actual["features"], "· 仅作影响提示，不代表验收")
