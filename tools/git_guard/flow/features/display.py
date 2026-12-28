"""A small overview by default, exact source details for a single feature."""
WORDS = {"pass": "通过", "passed": "通过", "failed": "失败", "fail": "未通过", "unknown": "?",
         "incomplete": "未覆盖全", "mixed": "不一致", "stale": "已过期", "pending": "等待",
         "accepted": "已认可", "deferred": "暂缓", "returned": "退回", "unmapped": "无指针",
         "changes-requested": "返工", "invalid": "无效", "suite-failed": "整套检查失败"}


def word(state):
    return WORDS.get(state, state)


def describe(data):
    remote = data["github"]
    target = data["target"]
    print("观测", data["observed"], "本机 main", data["main"])
    print("测试和试用版本", target["branch"], target["head"])
    if remote["missing"]:
        print("GitHub 未读取或证据不全", *remote["missing"])
    print("功能 · 定义 | 主线记录/待核分支 | 具名测试 | CI/审查 | 反馈待核 | 实测/本人")
    for key, row in data["features"].items():
        product = row["product"]
        count = len(row["attention"]) if data["relaySource"] == "local" else "?"
        tests = row["tests"]
        hits = sum(s == "ok" for s in tests["named"].values())
        score = word(tests["state"])
        if tests["named"] and tests["state"] not in ("unknown", "stale"):
            score += f' {hits}/{len(tests["named"])}'
        print(f'{key} {row["title"]} · {row["decision"]} | {len(row["main"])}/{len(row["pending"])} | '
              f'{score} | {word(row["ci"])}/{word(row["review"])} | {count} | '
              f'{word(product["live"]["state"])}/{word(product["human"]["state"])}')
    print("主线按任务记录计数。CI 和审查仅列待核分支。? 表示证据不足，历史结果仅供溯源。")
    if len(data["features"]) == 1:
        details(data, next(iter(data["features"].values())))


def details(data, row):
    remote = data["github"]
    print("产品目标", row["purpose"], "·", row["gap"])
    print("关联工单", *(f'#{k} {word(i["status"])}' + (f' 依赖阻塞 {i["blockedByCount"]}'
                     if i.get("blockedByCount") else "") for k, i in row["issues"].items()))
    for name in row["main"]:
        pr = data["mainPRs"][name]
        print("主线任务", name, data["mainRecords"][name], f'PR #{pr}' if pr else "")
    for bucket, names in (("history", row["historicalPRs"]), ("open", row["openPRs"])):
        for name in names:
            pr = remote[bucket][name]
            print("历史 PR" if bucket == "history" else "开放 PR", f'#{pr["number"]}', pr["sha"],
                  pr["link"], "CI", word(pr["ci"]), "审查", word(pr["review"]))
    for name in row["pending"]:
        branch = data["branches"].get(name)
        if branch:
            print("本地分支", name, branch["head"] or "?", branch["status"], branch["integration"],
                  *(f'{k}={word(v["state"])}' for k, v in branch["checks"].items()))
            if name in row["candidateTests"]:
                print("  该分支的关联测试", word(row["candidateTests"][name]["state"]))
    for key in row["feedback"]:
        item = data["feedback"][key]
        print("反馈", key, item["level"], item["action"], "→", word(item["state"]), item["sha"][:12])
    print("条目摘要", row["product"]["spec"])
    for key in ("human", "live"):
        if "source" in row["product"][key]:
            print(key, "依据", row["product"][key]["source"])
