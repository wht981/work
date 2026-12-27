"""Read the map from the same version as this tool. Never execute mapped content."""
from collections import Counter
from functools import lru_cache
import json
import os
from pathlib import Path
import re
import subprocess

from api_domains import DOMAINS
from ..risk import ROOT

AREAS = ("chat", "session", "bot", "project", "files", "delivery", "events",
         "execution", "harness", "coordination")
FIELDS = dict(zip("定义 产品 预期 换序 禁止 模块 接口 工单 场景 检查 缺口".split(),
                  "decision purpose goal edge never modules actions issues cases tests gap".split()))
DECISIONS = ("有约定", "待决定", "待定义", "延期")
MATRIX = {"T" + str(i) for i in range(11)}
SCENARIOS = "design/api/v0.1/SCENARIOS.md"
MAP = "tools/git_guard/module_map.json"
VERSION = ROOT.name if ROOT.parent.name == "work-policy" else "candidate"


def need(condition, message):
    if not condition:
        raise ValueError(message)


def read(path):
    in_policy = path == MAP or (path.endswith(".md") and path.startswith(("design/", "engineering/")))
    if VERSION != "candidate" and not in_policy:
        # Installed snapshots intentionally omit product code and API JSON.
        return subprocess.check_output(["git", "cat-file", "blob", VERSION + ":" + path],
                                       env=dict(os.environ, GIT_NO_LAZY_FETCH="1")).decode()
    source = ROOT / path
    need(source.resolve() == source and source.is_file(), f"路径失效或非普通文件 {path}")
    return source.read_text(encoding="utf-8")


def parse(area, text):
    cards = {}
    key = None
    for number, line in enumerate(text.splitlines(), 1):
        error = f"design/features/{area}.md:{number} 格式、编号或字段异常"
        if number == 1 and line.startswith("# "):
            continue
        if not line:
            continue
        need(line.isprintable(), error)
        if line.startswith("## "):
            key, _, title = line[3:].partition(" · ")
            need(re.fullmatch(area.upper() + r"-[0-9]{3}", key) and key not in cards and title.strip(), error)
            cards[key] = dict(title=title, area=area)
            continue
        name, _, raw = line[2:].partition(" ")
        field = FIELDS.get(name)
        need(key and line.startswith("- ") and field and field not in cards[key] and raw.strip(), error)
        if field in ("modules", "actions", "issues", "cases", "tests"):
            raw = [] if raw == "—" else raw.split()
            need(len(raw) == len(set(raw)), error)
        cards[key][field] = raw
    need(cards, f"{area} 没有条目")
    for key, card in cards.items():
        need(set(FIELDS.values()) <= card.keys(), f"{key} 缺字段")
        need(card["decision"] in DECISIONS and card["modules"], f"{key} 定义或模块无效")
        need(all(re.fullmatch(r"#[1-9]\d*", i) for i in card["issues"]), f"{key} 工单格式错误")
        card["issues"] = [int(i[1:]) for i in card["issues"]]
    return cards


def catalog():
    found = {p.name for p in (ROOT / "design/features").glob("*.md")}
    unknown = found - {"README.md"} - {f"{area}.md" for area in AREAS}
    need(not unknown, f"未登记的功能分区 {sorted(unknown)}")
    return {k: c for area in AREAS for k, c in parse(area, read(f"design/features/{area}.md")).items()}


def modules():
    return {key: row["root"] for key, row in json.loads(read(MAP)).items()}


def guides(card):
    roots = modules()
    return [roots[m] + "README.md" for m in card["modules"]]


def reference(ref, source):
    need(re.fullmatch(r"core/(?:[a-z0-9_]+/)+[a-z0-9_]+\.rs#[a-z_]\w*", ref), f"测试路径异常 {ref}")
    path, name = ref.split("#")
    text = source(path)
    need(len(re.findall(r"(?m)^\s*fn\s+" + name + r"\s*\(", text)) == 1 and
         re.search(r"(?m)^\s*#\[test\]\s+fn\s+" + name + r"\s*\(", text), f"测试缺失或歧义 {ref}")


def api_actions(source):
    common, unmatched = set(), set()
    for domain in DOMAINS:
        data = json.loads(source(f"design/api/domains/{domain}/contract.json"))
        formal = set(re.findall(r'(?m)^\s*(\w+)\("', source(f"contracts/src/api/{domain}.rs")))
        declared = {name for name, obj in data["exports"].items() if obj.get("kind") == "action"}
        common.update(f"{domain}.{name}" for name in declared & formal)
        unmatched.update(f"{domain}.{name}" for name in declared ^ formal)
    return common, unmatched


def validate(cards):
    source = lru_cache(maxsize=None)(read)
    roots = modules()
    actions, unmatched = api_actions(source)
    seen = set()
    issues = set(map(int, re.findall(r"\(https://github\.com/wht981/work/issues/(\d+)\)",
                                     source("engineering/STAGES.md"))))
    cases = Counter(re.findall(r"(?m)^\| (chat\.[a-z-]+) \|", source(SCENARIOS)))
    need(cases and max(cases.values()) == 1, "普通对话场景编号缺失或重复")
    used = set()
    goals = set(re.findall(r"(?m)^\| ([^ |\n]+) \|", source("design/PRODUCT.md")))
    for key, card in cards.items():
        need(card["purpose"] in goals, f"{key} 产品依据失效")
        for field, targets in (("actions", actions), ("cases", cases.keys() | MATRIX),
                               ("issues", issues), ("modules", roots.keys())):
            lost = set(card[field]) - targets
            need(not lost, f"{key} {field} 找不到 {sorted(lost)}")
        for guide in guides(card):
            need(source(guide).strip(), f"{key} 空模块说明 {guide}")
        for item in card["tests"]:
            need(any(item.startswith(roots[m]) for m in card["modules"]), f"{key} 检查与模块不符 {item}")
            reference(item, source)
        seen.update(card["cases"])
        used.update(card["actions"])
    need(not cases.keys() - seen, f"未关联原场景 {sorted(cases.keys() - seen)}")
    return dict(items=len(cards), actions=len(actions | unmatched), linked=len(used), domains=len(DOMAINS),
                scenarios=len(cases), matrix=sorted(seen & MATRIX, key=lambda s: int(s[1:])),
                unmapped=sorted((actions | unmatched) - used), unmatched=sorted(unmatched))
