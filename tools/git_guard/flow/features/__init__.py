"""Work product navigation. Nothing in this view grants permission or approves a feature."""
import argparse
from collections import Counter
import json

from ..inventory.readers import ERRORS
from .catalog import AREAS, DECISIONS, FIELDS, VERSION, catalog, guides, need, validate
from .impact import collisions, connected, current, select

ENTRY = "git work lifecycle features"
NOTICE = "仅导航。接口、关联工单、测试位置或合入记录均不证明可用。"


def hint(scopes, issues, *, changed=()):
    try:
        hits = {k: c for k, c in select(catalog(), scopes, issues, changed=changed).items()
                if c["decision"] != "延期"}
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
    for mode, desc in (("board", "功能与版本证据仪表盘"), ("summary", "定义分布"), ("list", "按域或来源查询"), ("show", "展开一个功能"),
                       ("current", "按当前任务和变化定位"), ("impact", "同时影响同一场景的在办分支"),
                       ("plan", "并行分工预检"), ("gaps", "待定义、待决定和未关联接口"), ("check", "静态核对引用")):
        cmd = sub.add_parser(mode, help=desc)
        cmd.add_argument("--json", action="store_true")
        if mode == "plan":
            cmd.add_argument("--bot-project", action="store_true", help="展开 #150 单 Bot 与项目材料十六线")
            cmd.add_argument("--continuity", action="store_true", help="展开 #150 会话连续性八线")
            cmd.add_argument("--conversation", action="store_true", help="展开 #150 普通对话七条分工")
            cmd.add_argument("--dispatch", action="store_true", help="只读核对主线、工单与 PR，生成分工回执")
            cmd.add_argument("--line", action="append", default=[],
                             help="功能编号[@工单号]=仓库相对路径，重复同一标识可追加范围")
        if mode == "show":
            cmd.add_argument("id")
        if mode == "board":
            cmd.add_argument("--id", help="只查看一个功能")
        if mode in ("board", "list", "impact", "gaps"):
            cmd.add_argument("area", nargs="?", choices=AREAS)
            cmd.add_argument("--scope", action="append", default=[], help="仓库相对路径，可重复")
            cmd.add_argument("--module", action="append", default=[])
            cmd.add_argument("--issue", type=int, action="append", default=[])
            cmd.add_argument("--scenario")
        if mode in ("board", "show"):
            cmd.add_argument("--online", action="store_true", help="按需读取关联 GitHub 工单和 PR")
            cmd.add_argument("--at", default="main", help="测试和产品记录对应的本地分支，默认 main")
            cmd.add_argument("--receipts", help="仓外实测与本人决定的来源记录")
            cmd.add_argument("--trust-receipts", help="已独立核实的记录文件 SHA-256")
        if mode in ("show", "current", "impact"):
            cmd.add_argument("--evidence", action="store_true", help="按需加入本机盘点与版本证据")
    return p


def locate(c):
    return dict(product="design/PRODUCT.md", guides=guides(c), map=f'design/features/{c["area"]}.md',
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
    if mode == "plan":
        from lifecycle import active
        from .plan import plan
        lines = args.line
        if args.bot_project:
            from bot_project import proposals
            need(not args.continuity and not args.conversation and not lines, "--bot-project 不可混用其他分工")
            lines = proposals()
        elif args.continuity:
            from continuity import proposals
            need(not args.conversation and not lines, "--continuity 不可混用 --conversation 或 --line")
            lines = proposals()
        elif args.conversation:
            from conversation import proposals
            need(not lines, "--conversation 已含七项，不可混用 --line")
            lines = proposals()
        return dict(out, plan=plan(cards, lines, list(active()), dispatching=args.dispatch))
    if mode == "summary":
        return dict(out, total=len(cards), areas={area: dict(Counter(
            c["decision"] for c in cards.values() if c["area"] == area)) for area in AREAS})
    if (mode in ("board", "impact") or getattr(args, "evidence", False) or
            (mode == "show" and (args.online or args.receipts or args.at != "main")) or
            (mode == "list" and args.issue and set(args.issue) - {n for c in cards.values() for n in c["issues"]})):
        cards = connected(cards)
    if mode == "show" or (mode == "board" and args.id):
        if mode == "board":
            need(not (args.area or args.module or args.issue or args.scope or args.scenario), "--id 请单独使用")
        key = args.id.upper()
        need(key in cards, f"未知功能 {key}")
        cards = {key: cards[key]}
        out["source"] = locate(cards[key])
    elif mode == "current":
        scopes, issues, changed = current()
        if issues and not args.evidence:
            cards = connected(cards)
        cards = select(cards, scopes, issues, changed=changed)
    else:
        all_cards = cards
        if mode == "gaps":
            audit = validate(cards)
            out.update(unmapped=audit["unmapped"], unmatched=audit["unmatched"])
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
    if mode == "board" or (mode == "show" and (args.online or args.receipts or args.trust_receipts or args.at != "main")):
        args.evidence = True
    if mode == "show":
        out["items"] = cards
    else:
        out["items"] = {k: {field: c[field] for field in ("title", "decision", "gap")} for k, c in cards.items()}
    if getattr(args, "evidence", False) and cards:
        from .board import observe
        from .receipts import load
        records = load(getattr(args, "receipts", None), getattr(args, "trust_receipts", None))
        out["evidence"] = observe(cards, at=getattr(args, "at", "main"), online=getattr(args, "online", False),
                                  records=records)
        if mode == "board":
            out["items"] = out["evidence"].pop("features")
            out["view"] = "board"
    return out


def display(out):
    print(f'地图 {out["version"]} · {NOTICE}')
    if "plan" in out:
        from .plan import display_plan
        return display_plan(out["plan"])
    if out.get("view") == "board":
        from .display import describe
        describe(dict(out["evidence"], features=out["items"]))
        return
    if "areas" in out:
        print(out["total"], "项")
        for area, counts in out["areas"].items():
            print(area, " ".join(f"{k} {n}" for k, n in counts.items()))
    if "audit" in out:
        audit = out["audit"]
        print(f'{audit["domains"]} 个接口域 · 关联 {audit["linked"]}/{audit["actions"]} 个动作')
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
            print("  产品和模块", source["product"], *source["guides"])
            print("  来源", source["map"], *source["contracts"], source["scenarios"] or "", source["runtime"] or "")
        print("  缺口", c["gap"])
    if "items" in out and not out["items"]:
        print("未命中已登记范围。")
    if "shared" in out:
        print("建议共同预演 · 按已关联的活跃工单估计，未判定冲突")
        for case, branches in out["shared"].items():
            print(case, *branches)
    if "unmapped" in out:
        print("尚未关联的接口，仅供查漏", *out["unmapped"])
    if out.get("unmatched"):
        print("仅在设计或正式接口一方出现，待核对", *out["unmatched"])
    if "evidence" in out:
        from .display import describe
        describe(out["evidence"])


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
