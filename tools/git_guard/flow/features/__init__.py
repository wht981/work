"""Work product navigation. Nothing in this view grants permission or approves a feature."""
import argparse
from collections import Counter
import json

from ..inventory.readers import ERRORS
from .catalog import AREAS, DECISIONS, FIELDS, VERSION, catalog, need, validate
from .impact import collisions, current, observe, select

ENTRY = "git work lifecycle features"
NOTICE = "仅导航。接口、关联工单、测试位置或合入记录均不证明可用。"


def hint(scopes, issues):
    try:
        hits = {k: c for k, c in select(catalog(), scopes, issues).items() if c["decision"] != "延期"}
    except ERRORS:
        return "功能地图无法读取，可用 " + ENTRY + " check 核对。"
    if not hits:
        return ""
    keys = " ".join(sorted(hits))
    if len(keys) > 390:
        keys = keys[:390].rsplit(" ", 1)[0] + f" … 共 {len(hits)} 项"
    return f"功能地图 · {keys} · {ENTRY} show 编号 查看，验收另核。"


def parser():
    p = argparse.ArgumentParser(prog=ENTRY, description=NOTICE)
    sub = p.add_subparsers(dest="mode", required=True)
    for mode, desc in (("summary", "定义分布"), ("list", "按域或来源查询"), ("show", "展开一个功能"),
                       ("current", "按当前任务和变化定位"), ("impact", "同时影响同一场景的在办分支"),
                       ("gaps", "待定义、待决定和未关联接口"), ("check", "静态核对引用")):
        cmd = sub.add_parser(mode, help=desc)
        cmd.add_argument("--json", action="store_true")
        if mode == "show":
            cmd.add_argument("id")
        if mode in ("list", "impact", "gaps"):
            cmd.add_argument("area", nargs="?", choices=AREAS)
            cmd.add_argument("--scope", action="append", default=[], help="仓库相对路径，可重复")
            cmd.add_argument("--module", action="append", default=[])
            cmd.add_argument("--issue", type=int, action="append", default=[])
            cmd.add_argument("--scenario")
        if mode in ("show", "current", "impact"):
            cmd.add_argument("--evidence", action="store_true", help="按需加入本机盘点与版本证据")
    return p


def locate(c):
    return dict(map=f'design/features/{c["area"]}.md',
                issues=[f"https://github.com/wht981/work/issues/{i}" for i in c["issues"]],
                contracts=sorted({f'contracts/src/api/{a.split(".")[0]}.rs' for a in c["actions"]}),
                scenarios="design/api/v0.1/SCENARIOS.md" if any(s.startswith("chat.") for s in c["cases"]) else None,
                runtime="engineering/RUNTIME-PLAN.md / #166" if any(s.startswith("T") for s in c["cases"]) else None)


def query(args):
    cards = catalog()
    mode = args.mode
    out = dict(version=VERSION, notice=NOTICE)
    if mode == "check":
        return dict(out, audit=validate(cards))
    if mode == "summary":
        return dict(out, total=len(cards), areas={area: dict(Counter(
            c["decision"] for c in cards.values() if c["area"] == area)) for area in AREAS})
    if mode == "show":
        key = args.id.upper()
        need(key in cards, f"未知功能 {key}")
        cards = {key: cards[key]}
        out["source"] = locate(cards[key])
    elif mode == "current":
        cards = select(cards, *current())
    else:
        all_cards = cards
        if mode == "gaps":
            out["unmapped"] = validate(cards)["unmapped"]
        if args.area:
            cards = {k: c for k, c in cards.items() if c["area"] == args.area}
        if args.issue or args.scope or args.module or args.scenario:
            cards = select(cards, args.scope, args.issue, args.module, args.scenario)
        if mode == "impact":
            from lifecycle import active
            out["shared"] = collisions(all_cards, list(active()), cards)
            if args.scenario and not (args.issue or args.module or args.scope):
                out["shared"] = {k: v for k, v in out["shared"].items() if k == args.scenario}
        if mode == "gaps":
            cards = {k: c for k, c in cards.items() if c["decision"] in DECISIONS[1:3] or
                     (c["decision"] != "延期" and not c["tests"])}
    if mode == "show":
        out["items"] = cards
    else:
        out["items"] = {k: {field: c[field] for field in ("title", "decision", "gap")} for k, c in cards.items()}
    if getattr(args, "evidence", False) and cards:
        out["evidence"] = observe(cards)
    return out


def display(out):
    print(f'地图 {out["version"]} · {NOTICE}')
    if "areas" in out:
        print(out["total"], "项")
        for area, counts in out["areas"].items():
            print(area, " ".join(f"{k} {n}" for k, n in counts.items()))
    if "audit" in out:
        audit = out["audit"]
        print(f'引用核对通过 · {audit["items"]} 项 · {audit["scenarios"]} 个原场景 · 矩阵编号', *audit["matrix"])
    for key, c in out.get("items", {}).items():
        print(key, c["title"], "·", c["decision"])
        if "source" in out:
            for title, field in FIELDS.items():
                if field in ("gap", "decision"):
                    continue
                val = c[field]
                if field == "issues":
                    val = [f"#{i}" for i in val]
                print(" ", title, " ".join(val) or "—" if isinstance(val, list) else val)
            source = out["source"]
            print("  来源", source["map"], *source["contracts"], source["scenarios"] or "", source["runtime"] or "")
        print("  缺口", c["gap"])
    if "items" in out and not out["items"]:
        print("未命中已登记范围。")
    if "shared" in out:
        print("建议共同预演 · 按已关联的活跃工单估计，未判定冲突")
        for case, branches in out["shared"].items():
            print(case, *branches)
    if "unmapped" in out:
        print("试点五域尚未关联的接口，仅供查漏", *out["unmapped"])
    if "evidence" in out:
        data = out["evidence"]
        print("本机 main", data["main"], "观测于", data["observed"])
        for name, sha in data["mainRecords"].items():
            print("主线任务记录", name, sha)
        for name, row in data["branches"].items():
            print("分支", name, row["head"] or "?", row["integration"], row["status"])
        if data["current"]:
            print("当前任务观测", json.dumps(data["current"], ensure_ascii=False))
        print("离线查询。CI、真实接入、独立审查与本人验收未知。")


def command(argv):
    args = parser().parse_args(argv)
    try:
        result = query(args)
    except ERRORS as exc:
        if args.json:
            print(json.dumps({"error": str(exc)}, ensure_ascii=False))
            return 1
        raise SystemExit("功能地图查询失败，未推断状态。" + str(exc)) from exc
    if args.json:
        print(json.dumps(result, ensure_ascii=False, sort_keys=True))
    else:
        display(result)
    return 0
