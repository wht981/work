"""Plain text, usable in a terminal or saved as a local report. No terminal escapes."""
from .common import WEB

STATES = {"unknown": "未知", "current": "本次", "stale": "过期", "absent": "未挂载",
          "dirty": "有未提交", "clean": "干净", "failed": "失败", "passed": "通过",
          "pass": "记录匹配", "invalid": "记录不合规", "pending": "未完成",
          "changes-requested": "需返工", "incomplete": "不完整"}


def label(value):
    return STATES.get(value, value)


def show_report(report):
    print(f"\n实际预演 · {label(report['status'])}  {report['reason']}")
    if "generatedAt" not in report:
        return
    print(f"  {report['generatedAt']}  main {report['baseSha']}  证据 {report['evidence']} 条  待确认 {report['pending']} 项")
    print("  报告 SHA-256", report["digest"])
    for i, item in enumerate(report["candidates"], 1):
        ref = f"PR #{item['pr']}" if item["pr"] else item["source"]
        print(f"  {i}. {ref}  {item['branch']}  {item['sha']}")
    if report["checks"]:
        print("  文件所列检查  " + "  ".join(f"{c['name']} {label(c['status'])}" for c in report["checks"]))
    if report["excluded"]:
        print("  排除  " + "、".join(report["excluded"]))


def show_branch(name, branch, verbose):
    row, pr = branch["local"], branch["pr"]
    print(f"\n  #{branch['issue']}  {name}  ·  {branch['issueStatus']}  ·  本人验收 {branch['acceptance']}")
    if row:
        print(f"    {row['owner']}  {row['goal']}")
        print(f"    任务 {row['task']}  工作树 {label(row['tree'])}  范围 {row['scopeCount']} 项  "
              f"提交 {row['sha'][:10]}  +{row['ahead']} −{row['behind']}  {row['updated']}")
        if verbose:
            if row["committed"] != "unknown":
                print(f"    本地 git show {row['sha']}:engineering/tasks/{name}.json")
            else:
                print(f"    核查该工作树 engineering/tasks/{name}.json")
    if pr:
        stage = ("旧快照 " if branch["prCached"] else "") + ("草稿" if pr["draft"] else "正式")
        print(f"    PR #{pr['number']} {stage}  {pr['sha'][:10]}  CI {label(pr['ci'])}  "
              f"独立审查 {label(pr['review'])}  {pr['updated']}")
        if verbose:
            print(f"    {WEB}/pull/{pr['number']}  {WEB}/pull/{pr['number']}/checks")
    for signal in branch["signals"]:
        print("    ! " + signal)


def render(result, opts):
    main, work, archive = result["main"], result["branches"], result["archived"]
    print(f"Work 开发总览  ·  {result['asOf']}  ·  本人验收只查原记录")
    for name, source in result["sources"].items():
        print(f"  {name:<7} {label(source['state'])}  {source['asOf'] or '—'}  {source['reason']}")
    if any(s["state"] == "stale" for s in result["sources"].values()):
        print("  ! 过期来源的所有字段仅供追溯，不代表当前结果。")
    print(f"\n本地 main  {main.get('sha', '未知')}  {main.get('updated', '')}  {label(main.get('tree','unknown'))}")
    print("  GitHub main", result["githubMain"] or "未知", " ·  纳入任务", len(archive))
    if main:
        print(f"  {WEB}/commit/{main['sha']}")
    if result["sources"]["prs"]["state"] == "current":
        prs = [item["pr"] for item in work.values() if item["pr"]]
        print(f"  已匹配开放 PR {len(prs)}  ·  草稿 {sum(p['draft'] for p in prs)}  ·  "
              f"CI 通过 {sum(p['ci'] == 'passed' for p in prs)}  ·  "
              f"审查记录匹配 {sum(p['review'] == 'pass' for p in prs)}")
    print("\n需要处理  ·  缺失来源须另查")
    for key, action in result["actions"].items():
        source = {"pr": "prs", "issue": "issues", "relay": "relay"}.get(key.partition("/")[0])
        prefix = "旧快照 · " if source and result["sources"][source]["state"] != "current" else ""
        print("  " + prefix + action)
    for key in ("git", "relay", "issues", "prs"):
        if result["sources"][key]["state"] != "current":
            print(f"  {key} 未核实 → 汇总方恢复来源后重查")
    show_report(result["rehearsal"])
    candidates = [f"#{b['pr']['number']}" if b["pr"] else name for name, b in work.items() if b["candidate"]]
    print("\n可提请预演（PR 编号或本地分支，须由 #122 复核）")
    print("  " + ("、".join(candidates) or "无已核对建议"))
    print(f"\n未合入与待核对  ·  {len(work)} 条  ·  +领先 −落后 main")
    for name, branch in work.items():
        if branch["pr"] and branch["pr"]["number"] == 53:
            continue
        show_branch(name, branch, opts.all)
    for name, branch in work.items():
        if branch["pr"] and branch["pr"]["number"] == 53:
            print("\n单独核对 · #53")
            show_branch(name, branch, opts.all)
    history = sorted(archive.items(), key=lambda pair: pair[1]["updated"], reverse=True)
    print("\n主线已纳入的任务  ·  按任务记录追溯，不推断上线或本人验收")
    for name, item in history if opts.all else history[:6]:
        ref = f"PR #{item['pr']}" if item["pr"] else name
        print(f"  {item['updated'][:10]}  {item['sha'][:9]}  {ref}  {item['goal']}")
        if opts.all:
            print(f"    {WEB}/blob/{item['sha']}/engineering/tasks/{name}.json  {item.get('retained','')}")
    if opts.all:
        print("\n工单  ·  状态标签与关闭状态分列")
        for key, item in sorted(result["issues"].items(), key=lambda p: int(p[0])):
            print(f"  {WEB}/issues/{key}  {item['state']} {item['status']}  {item['title']}")
    scope = result["coverage"]
    detached = len(scope["detached"]) if scope["detached"] is not None else "未知"
    omitted = scope["omittedPRs"] if scope["omittedPRs"] is not None else "未知"
    print(f"\n无分支工作树 {detached}  非任务分支 {scope['ignored'] if main else '未知'}  "
          f"未匹配 PR {omitted}  ·  --all 查看主线全表、工单和证据入口")
    print(f"  {WEB}/issues/编号  ·  {WEB}/pull/编号  ·  git work relay show 问题编号")
