"""Only synthetic examples. Read the review table, never run code from other branches."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess

HERE = Path(__file__).resolve().parents[1]
D = "9ab0a44ac8db72c582817d863c88cae1ae0a1e90"
A = "aee9452f84f7c0d8e9968096660c258853b4c0bc"

# Frozen #9 inputs. No expected counts or results are passed to the rehearsal.
CASES = {
    "chat.ready": ("reply", "通则"),
    "chat.loading": ("loading", "通则"),
    "chat.empty": ("empty", "通则"),
    "chat.offline": ("offline", "通则"),
    "chat.denied": ("denied", "无许可"),
    "chat.not-sent": ("not-sent", "申请失败"),
    "chat.unknown": ("lost", "丢回执"),
    "chat.revoked": ("revoked", "失权"),
    "chat.expired": ("expired", "失权"),
    "chat.accepted": ("accepted", "单写"),
}
REFS = {
    "无许可": "no_grant_and_manual_report_never_reach_service",
    "申请失败": "failed_acquire_is_final_and_releases_writer_only_for_fresh_grant",
    "丢回执": "lost_receipt_reopens_unknown_and_only_reads_original_attempt",
    "失权": "no_lookup_without_live_read_scope",
    "单写": "once_only_and_single_writer",
}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def rehearse(fixture):
    """Count effects at the simulated recipient. No IPC or native connection."""
    sent, reads = [], []
    original = ("W", "A", "a7", "T", "原稿")
    if fixture in {"loading", "empty", "offline", "denied"}:
        state = "blocked"
    elif fixture == "not-sent":
        state = "not-sent"  # instance unavailable before the transport
    else:
        sent.append(original)
        state = {"reply": "reply", "accepted": "accepted"}.get(fixture, "unknown")
    if state == "unknown":
        now = 20 if fixture == "expired" else 19
        visible = fixture != "revoked" and now < 20
        # Two deliberate actions. Duplicate delivery of Q1 and a late Q3 are probes.
        seen = set()
        for click, match in [("Q1", False), ("Q1", True), ("Q2", True), ("Q3", True)]:
            if not visible or state != "unknown" or click in seen:
                continue
            seen.add(click)
            reads.append(sent[0])
            if match:
                state = "accepted"
        require(all(item is original for item in reads), "核对串线")
        if fixture == "lost":
            require(seen == {"Q1", "Q2"}, "重复核对或错误受理")
    return str(len(sent)), str(len(reads)), state


def switch_back():
    """Probe two independent decisions: apply a catalog vs attach a receipt."""
    # Same display name and thread number, distinct scope. Minute 5 is expiry.
    first = ("W", "A", "a7", 1)
    other = ("W", "B", "a7", 2)
    active = ("W", "A", "a7", 3)
    catalogs = [
        (first, "m7", 5, True),
        (other, "m7", 5, True),
        (active, "m7", 5, False),
        (active, "m7", 4, True),
        (active, "m9", 5, True),
    ]

    def available(now):
        return [model for scope, model, expiry, allowed in catalogs
                if scope == active and now < expiry and allowed]

    require(available(4) == ["m9"] and available(5) == [], "目录错用、撤权或到期")
    # A receipt remains bound to the frozen original, never to the active selection.
    original = ("W", "A", "a7", "T1", "B")
    wrong = [
        ("复核", "A", "a7", "T1", "B"),
        ("W", "A", "fork", "T1", "B"),
        ("W", "B", "a7", "T1", "B"),
        ("W", "A", "a7", "T2", "B"),
        ("W", "A", "a7", "T1", "C"),
    ]
    before = {"M1": "unknown", "M2": "unknown", "稿": ("新文字", 0, 2, "backward")}

    def receive(events):
        view = before.copy()
        for identity, receipt in events:
            if identity == original and receipt.strip():
                view["M1"] = "accepted"
        return view

    ignored = [(item, "回执") for item in wrong] + [(original, " ")]
    require(receive(ignored) == before, "错认其他对话、线程、环境、尝试、版本或空回执")
    late = [(original, "回执")] * 2 + ignored
    require(receive(late) == dict(before, M1="accepted"), "迟到回执覆盖现场或状态倒退")
    print("同一对话 A → B → A 的目录和回执检查通过")


def session_examples():
    """Replay the #38 example against synthetic native threads, without a client."""
    doc = (HERE / "DOMAIN.md").read_text(encoding="utf-8")
    table = doc.partition("## 离线推演")[2]
    rows = [tuple(c.strip() for c in line.strip("|").split("|"))
            for line in table.splitlines() if line.startswith("| ")][2:]
    # One synthetic account and profile. The two harnesses reuse thread number 7.
    s1, s2, s3, s4 = ("A", 7), ("B", 7), ("A", 8), ("A", 9)
    owners, history = {s1: "设计"}, {s1: ["问题", "结论"]}
    attempts = []

    def open_chat(chat, session):
        if session in owners:
            return ("原对话" if owners[session] == chat else "拒绝"), "无"
        owners[session], history[session] = chat, []
        return "新上下文", "无"

    def fork(key, returned, exact=True):
        if key in attempts:
            return "只核对原尝试", "无"
        if not exact:
            return "改选方式", "无"
        attempts.append(key)
        if returned is None:
            return "未知", "无"
        if returned in owners:
            return "拒绝绑定", "无"
        owners[returned] = "试验"
        history[returned] = history[s1][:1]
        return "新上下文", "、".join(history[returned])

    def handoff(confirmed=True, version=1, allowed=True):
        if not confirmed:
            return "已取消", "无"
        if not allowed or owners[s3] != "复核":
            return "拒绝", "无"
        if version != 1:
            return "重新预览", "无"
        history[s3].append("稿件")
        return "已交接", "稿件"

    actual = []

    def step(label, result):
        actual.append((label, *result))

    step("另一个窗口打开设计 Chat", open_chat("设计", s1))
    step("空闲 S1 给复核 Chat 接续", open_chat("复核", s1))
    step("设计 Chat 切到 S2", open_chat("设计", s2))
    step("分叉只能复制整段", fork("full", s4, exact=False))
    step("分叉返回原 S1", fork("collision", s1))
    step("新分叉获准并返回 S4", fork("approved", s4))
    history[s1].append("修订")
    step("设计 Chat 继续写 S1", ("仅原上下文", history[s1][-1]))
    history[s4].append("备选")
    step("试验 Chat 继续写 S4", ("仅分叉", history[s4][-1]))
    step("复核 Chat 打开 S3", open_chat("复核", s3))
    step("给 S3 交接前取消", handoff(confirmed=False))
    step("确认后稿件换版", handoff(version=2))
    step("确认后披露权撤回", handoff(allowed=False))
    step("另批给 S3 交接指定稿", handoff())
    require(fork("lost", None) == ("未知", "无"), "分叉结果误报")
    step("新分叉丢失回执后再次点击", fork("lost", None))
    require(rows == actual, "分叉与显式交接的步骤、结果或带入范围不符")
    require(attempts == ["collision", "approved", "lost"], "预览误建线程或重复派发")
    require(owners == {s1: "设计", s2: "设计", s3: "复核", s4: "试验"}, "跨对话复用线程")
    require(history == {s1: ["问题", "结论", "修订"], s2: [], s3: ["稿件"],
                        s4: ["问题", "备选"]}, "上下文串入或分叉点错误")
    print(f"会话归属、分叉与交接通过，{len(rows)} 步，独立核对四份上下文")


def matrix(markdown):
    rows = []
    for line in markdown.splitlines():
        if not line.startswith("|"):
            continue
        fields = [s.strip() for s in line.split("|")[1:-1]]
        if fields[0] == "ID":
            require(len(fields) == 12, "表头")
            continue
        if fields[0] != "---" and (len(fields) == 12 or fields[0].startswith("chat.")):
            rows.append(fields)
    return rows


def check(rows):
    found = {}
    for row in rows:
        require(len(row) == 12 and all(row), "缺列或空值")
        key = row[0]
        require(key in CASES, "未知 ID " + key)
        require(key not in found, "重复 ID " + key)
        fixture, ref = CASES[key]
        require(row[9] == ref, "依据错配 " + key)
        require(row[10:] == ["—", "—"], "无接口或联调证据 " + key)
        observed = rehearse(fixture)
        require(tuple(row[6:9]) == observed, f"{key} 计数或结果应为 {observed}")
        found[key] = observed
    require(found.keys() == CASES.keys(), f"遗漏 {sorted(CASES.keys() - found.keys())}")
    return found


def negative(rows):
    def change(key, column, value):
        copy = [row[:] for row in rows]
        next(row for row in copy if row[0] == key)[column] = value
        return copy

    probes = {
        "遗漏": rows[:-1],
        "重复": rows + [rows[0]],
        "替换": change("chat.ready", 0, "chat.other"),
        "缺禁止项": change("chat.ready", 5, ""),
        "未发误计": change("chat.not-sent", 6, "1"),
        "撤权仍查": change("chat.revoked", 7, "1"),
        "过期仍查": change("chat.expired", 7, "1"),
        "少查": change("chat.unknown", 7, "1"),
        "重发": change("chat.unknown", 6, "2"),
        "冒充完成": change("chat.accepted", 8, "completed"),
        "错误依据": change("chat.loading", 9, "单写"),
        "虚构接口": change("chat.ready", 10, "send"),
        "虚构实接": change("chat.ready", 11, "已实接"),
    }
    for name, bad in probes.items():
        try:
            check(bad)
        except ValueError:
            continue
        raise ValueError("漏报反例 " + name)
    print(f"拒绝 {len(probes)} 个反例")


def work_example(objects):
    """Exercise pairwise links in the example, without an assignment record."""
    sample = objects.partition("## 并行开发样例\n")[2].partition("**双向查。**")[0]
    rows = [tuple(c.strip() for c in line.strip("|").split("|"))
            for line in sample.splitlines() if line.startswith("| ")][2:]
    require(len(rows) == 10 and all(len(r) == 4 and all(r) for r in rows),
            "样例应为十行任务关系，每行只有端点类型、端点、任务、标记")
    links = {(kind, who, task): role for kind, who, task, role in rows}
    require(len(links) == len(rows), "同一对端点有多个当前标记")
    require(set(links.values()) == {"related", "assigned"}, "未知关系标记")
    require({t: v for (k, w, t), v in links.items() if (k, w) == ("Chat", "设计")} ==
            {"#38": "assigned", "#9": "related", "#13": "related"}, "设计 Chat 关系不符")
    require({(k, w): v for (k, w, t), v in links.items() if t == "#38"} == {
        ("Chat", "汇总"): "related", ("Chat", "设计"): "assigned",
        ("Chat", "复核"): "assigned", ("Bot", "R"): "assigned", ("Bot", "D"): "related"
    }, "#38 负责标记不符")
    require(all(links.get((k, w, t)) == "assigned" for k, w, t in [
        ("Chat", "复核", "#9"), ("Bot", "R", "#9"), ("User", "H", "#13")
    ]), "另两项任务的独立标记缺失")
    links["Chat", "复核", "#38"] = "related"
    require(links["Bot", "R", "#38"] == links["Chat", "复核", "#9"] == "assigned",
            "调整一条关联不能改动其他负责标记")


def workspace_examples():
    """Compare documented guards with synthetic observations, never touching user files."""
    doc = (HERE / "LIFECYCLE.md").read_text(encoding="utf-8")
    sample = doc.partition("## 离线反例")[2]
    rows = [[c.strip() for c in line.strip("|").split("|")]
            for line in sample.splitlines() if line.startswith("| ")][2:]
    approved = dict(repo="work", tree="38", head="C", content="v2", writable=True,
                    reachable=True, enabled=True, task="active", paused=False)
    variants = {
        "无变化": {}, "Project 归档": {"project_archived": True},
        "Chat 归档": {"chat_archived": True}, "Task 暂停": {"paused": True},
        "Task 取消": {"task": "cancelled"}, "Bot 停用": {"enabled": False},
        "切至 main": {"tree": "main"}, "切至 #13 工作树": {"tree": "13"},
        "同路径换仓库": {"repo": "other"}, "同 HEAD 文件换版": {"content": "v3"},
        "目录失联": {"reachable": False}, "写权撤回": {"writable": False},
    }
    require(len(rows) == len(variants) and all(len(row) == 3 for row in rows)
            and {row[0] for row in rows} == set(variants), "生命周期与文件反例缺失或重复")
    for label, expected, receipt in rows:
        current = {**approved, **variants[label]}
        allowed = all(current[k] == v for k, v in approved.items())
        require(expected == ("通过" if allowed else "阻止") and receipt == "原运行",
                "新动作预检或原回执归属不符 " + label)
    print(f"生命周期和工作位置检查通过，{len(rows)} 个合成场景")


def git_examples():
    """Exercise the proposed gates in memory. Never run Git or a harness."""
    sample = (HERE / "GIT.md").read_text(encoding="utf-8").partition("## 离线样例")[2]
    rows = [[c.strip() for c in line.strip("|").split("|")]
            for line in sample.splitlines() if line.startswith("| ")][2:]
    variants = {
        "普通目录": {"缺 Git": {"git": False}},
        "创建": {"Harness 不可用": {"harness": False}, "路径已占用": {"free": False},
               "原尝试未知": {"unknown": True}},
        "接续写入": {"换 Harness 复核通过": {"harness": True}, "旧写入未核清": {"idle": False},
                  "缺 Git": {"git": False}, "新环境不可达": {"harness": False}},
        "完成任务": {"无变化": {}},
        "移除": {"无变化": {}, "主工作树": {"primary": True},
               "Harness 管理": {"owner": "harness"}, "外部管理": {"owner": "external"},
               "归属未知": {"owner": None}, "确认后换树": {"checkout": "replacement"},
               "未跟踪文件": {"clean": False}, "旧写入未核清": {"idle": False},
               "原尝试未知": {"unknown": True}},
    }
    expected = {(op, label) for op, cases in variants.items() for label in cases}
    require(len(rows) == len(expected) and all(len(r) == 4 for r in rows)
            and {(r[0], r[1]) for r in rows} == expected, "Git 样例缺失、重复或多列")

    def preflight(op, *, git=True, harness=True, free=True, idle=True, unknown=False,
                  owner="work", primary=False, checkout="38", clean=True):
        if op == "完成任务":
            return "保留", 0
        if op == "普通目录":
            return "可用", 0
        if unknown:
            return "只核对", 0
        if git:
            if op == "接续写入" and harness and idle:
                return "可用", 0
            if op == "创建" and free:
                return "可提交", 1
            if (op == "移除" and owner == "work" and not primary
                    and idle and clean and checkout == "38"):
                return "可提交", 1
        return "阻止", 0

    for op, label, result, calls in rows:
        decision, writes = preflight(op, **variants[op][label])
        require((decision, str(writes)) == (result, calls), f"Git 预检或调用次数不符 {op} {label}")
    print(f"可选 Git 与工作位置检查通过，{len(rows)} 个合成场景")


def message_runs():
    """One profile, explicit inputs. Compare the table with an in-memory dispatch log."""
    doc = (HERE / "MESSAGING.md").read_text(encoding="utf-8")
    table = doc.partition("## 消息与派发的离线推演")[2]
    rows = [tuple(c.strip() for c in line.strip("|").split("|"))
            for line in table.splitlines() if line.startswith("| ")][2:]
    registered, used, sent, unknown = {}, set(), [], set()
    actual = []

    def record(label, result):
        actual.append((label, result, str(len(registered)), str(len(sent))))

    def submit(label, key, frozen, permit, *, ready=True, outcome=""):
        if key in registered:
            original, result = registered[key]
            return record(label, result if original == frozen else "冲突")
        if not ready:
            return record(label, "缺版本")
        if frozen in unknown:
            return record(label, "只核对")
        if not permit or permit in used:
            return record(label, "拒绝")
        used.add(permit)
        run = f"T{len(registered) + 1}"
        registered[key] = frozen, run + outcome
        if outcome != " 未发":
            sent.append(run)
        if outcome == " 未知":
            unknown.add(frozen)
        record(label, run + outcome)

    update = ("M1", "Codex", "更新并展示")
    review = ("M2", "OpenCode", "只读复核 C")
    check = ("M3", "Codex", "检查")
    record("只看已有进度", "本地读取")
    submit("M1 用 K1 更新并展示", "K1", update, "a")
    submit("同内容重复 K1", "K1", update, "a")
    submit("K1 换目标", "K1", ("M1", "OpenCode", update[2]), "a")
    submit("M2 用 K2 改稿", "K2", ("M2", "Codex", "改稿"), "b")
    submit("改稿仅受理就要求复核", "early", review, None, ready=False)
    submit("已取得稿件但没有复核许可", "denied", review, None)
    submit("M2 用 K3 另批复核", "K3", review, "c")
    submit("M3 用 K4 申请实例失败", "K4", check, "d", outcome=" 未发")
    submit("换号复用已耗许可", "reuse", check, "d")
    submit("M3 用 K5 重新批准后断线", "K5", check, "e", outcome=" 未知")
    submit("换号重做未知动作", "repeat", check, "f")
    submit("无消息的 Git 界面操作", "K6", (None, "Git", "创建工作树"), "g")
    require(rows == actual, "消息来源、Run 归属或累计派发次数不符")
    require([source[0] for source, _ in registered.values()] ==
            ["M1", "M2", "M2", "M3", "M3", None], "消息与运行关联错误")
    require(sent == ["T1", "T2", "T3", "T5", "T6"] and used == set("abcdeg"),
            "重复发送或许可核销错误")
    print(f"消息与派发检查通过，{len(rows)} 步，{len(registered)} 次尝试，{len(sent)} 次模拟派发")


def coordination_examples():
    """Each case starts with a submitted draft. No model, Git or native process."""
    doc = (HERE / "COORDINATION.md").read_text(encoding="utf-8")
    table = doc.partition("## 离线推演")[2]
    rows = [tuple(c.strip() for c in line.strip("|").split("|"))
            for line in table.splitlines() if line.startswith("| ")][2:]
    cases = {(p, "正常"): {} for p in "BCD"}
    cases.update({
        ("B", "只有回复文字"): {"tool": False},
        ("B", "伪造发起方"): {"claimed": "other"},
        ("C", "还没有稿件版本"): {"version": None},
        ("D", "许可撤回"): {"allowed": False},
        ("B", "委托达到深度上限"): {"remaining": 0},
        ("C", "预算不足"): {"budget": 0},
        ("B", "重放相同工具提议"): {"repeat": True},
        ("D", "重放同一步骤"): {"repeat": True},
        ("C", "登记后申请实例失败"): {"acquired": False},
        ("B", "断线后重放提议"): {"lost": True, "repeat": True},
    })
    require(len(rows) == len(cases) and all(len(r) == 6 for r in rows)
            and {r[:2] for r in rows} == cases.keys(), "跨环境案例缺失或重复")

    def simulate(path, *, tool=True, claimed=None, version="v2", allowed=True,
                 remaining=1, budget=1, acquired=True, lost=False, repeat=False):
        draft, review = path + "1", path + "2"
        director = "C0" if path == "C" else None
        parents = {director: None} if director else {}
        parents[draft] = director
        source = {"B": draft, "C": director, "D": None}[path]
        submitted, sent, native = {}, list(parents), {}
        key = (source, "tool-call-1") if source else ("flow-1", "step-2")

        def propose():
            if key in submitted:
                return submitted[key]
            if not tool:
                return "缺提议"
            if claimed is not None and claimed != source:
                return "拒绝"
            if version is None:
                return "等待"
            if not allowed or remaining <= 0 or budget <= 0:
                return "拒绝"
            require(review not in parents and (source is None or source in parents),
                    "发起方缺失、重复登记或形成环")
            parents[review] = source
            status = "确定未发"
            if acquired:
                sent.append(review)
                status = "结果未知" if lost else "已受理"
                if not lost:
                    native[review] = ("OpenCode", "review-session", "external-7")
            submitted[key] = status
            return status

        status = propose()
        if repeat:
            require(propose() == status, "重放改变复核结果")
        require((review in native) == (status == "已受理"), "合成原生引用归属错误")
        parent = (parents[review] or "无") if review in parents else "—"
        return str(len(parents)), str(len(sent)), parent, status

    for path, label, *expected in rows:
        require(simulate(path, **cases[path, label]) == tuple(expected),
                f"发起方、复核状态或次数错误 {path} {label}")
    print(f"跨 Harness 协作检查通过，{len(rows)} 个合成案例")


def review_returns():
    """Synthetic B path. Viewing a report, returning a tool result and dispatching differ."""
    doc = (HERE / "COORDINATION.md").read_text(encoding="utf-8")
    section = doc.partition("## 临时复核怎样返回")[2].partition("\n## ")[0]
    rows = [[cell.strip() for cell in line.strip("|").split("|")]
            for line in section.splitlines() if line.startswith("| ")][2:]
    cases = {
        "仅受理": dict(complete=False, waiting=True),
        "原工具等待": dict(waiting=True),
        "报告重复到达": dict(waiting=True, repeats=2),
        "原运行结束": {},
        "用户要求接续": dict(trigger="user"),
        "已授权规则重复触发": dict(trigger="rule", repeats=2),
        "交还结果未知": dict(unknown=True, trigger="rule"),
        "披露许可撤回": dict(allowed=False, waiting=True, trigger="rule"),
        "S1 被占用": dict(busy=True, trigger="user"),
        "已换成 D 版": dict(current="D", trigger="rule"),
        "明确分叉跟进": dict(fork=True),
    }
    require(len(rows) == len(cases) and {row[0] for row in rows} == cases.keys(),
            "复核返回案例缺失或重复")

    def simulate(*, complete=True, waiting=False, repeats=1, trigger=None,
                 allowed=True, busy=False, current="C", unknown=False, fork=False):
        owners = {"S1": "设计", "S2": "设计"}
        runs = {"B1": "S1", "B2": "S2"}
        reports, delivered = set(), {}
        for _ in range(repeats):
            if not complete:
                continue
            key = ("B2", "C", "报告1")
            reports.add(key)
            if key in delivered or not allowed or current != key[1]:
                continue
            if unknown:
                delivered[key] = "待核对"
            elif waiting:
                delivered[key] = "B1 原工具"
            elif trigger in ("user", "rule") and not busy:
                require("B3" not in runs, "重复接续")
                runs["B3"] = "S1"
                delivered[key] = "B3 新派发"
        if fork and reports:
            owners["S3"] = "跟进"
        require(owners[runs["B2"]] == owners[runs["B1"]] and runs["B1"] != runs["B2"],
                "临时复核改变 Chat 或复用原 Session")
        return [str(len(set(owners.values()))), str(len(owners)), str(len(reports)),
                next(iter(delivered.values()), "无"), str(len(runs))]

    for label, *expected in rows:
        require(simulate(**cases[label]) == expected, "复核报告返回或接续错误 " + label)
    print(f"复核返回检查通过，{len(rows)} 个合成案例")


def overview():
    """Cross-check module ownership without treating the proposal as production types."""
    readme, objects, catalog = [
        (HERE / name).read_text(encoding="utf-8")
        for name in ("README.md", "OBJECTS.md", "CATALOG.md")
    ]
    groups = re.findall(r"^\| \*\*(.+?)\*\* [^|]+\| ([^|]+)\|", readme, re.M)
    sections = re.split(r"^## (.+)$", catalog, flags=re.M)
    require(len(groups) == 5, "总览应有五组职责")
    keys = []
    for group, summary in groups:
        require(sections.count(group) == 1, "接口分组缺失或重复 " + group)
        section = sections[sections.index(group) + 1]
        for line in section.splitlines():
            if not re.match(r"^\| [0-9]", line):
                continue
            cells = [cell.strip() for cell in line.strip("|").split("|")]
            require(len(cells) == 4 and all(cells), "缺职责、查询、操作或结果")
            name = cells[0].split(" · ")[0]
            require(name in summary, "总览与目录不符 " + name)
            keys.append(name.split()[0])
    expected = [f"{n:02}" for n in range(1, 16)]
    require(keys == expected, "模块编号缺失、重复或错序")
    owners = re.findall(r"^\| (\d+) \|", objects, re.M)
    require(set(owners) == set(keys), "对象归属与目录不符")
    require("04 对话与消息" in catalog and "拆分请求" not in catalog
            and not re.search(r"^\| 04 \| [^|]*Request", objects, re.M)
            and "[请求]" not in readme and "requestId" in readme,
            "独立 Request 残留或 API 去重标识缺失")
    work_example(objects)
    print("并行样例通过，十条两端关系及局部改标")
    workspace_examples()
    git_examples()
    session_examples()
    message_runs()
    coordination_examples()
    review_returns()
    print(f"总览与目录一致，{len(keys)} 个模块，{len(owners)} 组对象关系")


def sources(found, markdown):
    def show(sha, path):
        # Never fetch a missing object in a partial clone.
        return subprocess.check_output(
            ["git", "--no-replace-objects", "show", f"{sha}:{path}"],
            cwd=HERE, encoding="utf-8",
            env=dict(os.environ, GIT_NO_LAZY_FETCH="1", GIT_ALLOW_PROTOCOL=""),
        )

    prefix = "engineering/p0/D/"
    js = show(D, prefix + "collab/chat.js")
    registry, = json.loads(show(D, prefix + "collab/registry.json"))
    notes = show(D, prefix + "COMPOSER-API.md")
    api = show(A, "contracts/API.md")
    execution = show(A, "core/src/execution.rs")
    tests = show(A, "core/src/boundary.rs")
    provider = registry["provider"]
    require(registry["id"] == "chat" and provider["revision"] == A
            and provider["feedback"] == "9-13-ui-contract-pilot rev 2"
            and registry["api"] is None and registry["integration"] is None, "登记范围变化")
    require(all(sha in (HERE / "CHECKS.md").read_text(encoding="utf-8")
                for sha in (A, D)), "复跑记录版本不符")
    commands = re.findall(r"^\| `([a-z_]+)` \|", api.split("## 数据结构")[0], re.M)
    require(sorted(commands) == ["finish", "read", "save", "select_report"], "v1 命令不符")
    for name in ("mock_approve", "dispatch", "reconcile"):
        require(f"pub fn {name}(" in execution, "缺核心定位 " + name)
    # Specific to the pinned literal layout. Fail on unfamiliar syntax; never eval JS.
    aliases = dict(re.findall(r"const (\w+)='(\w+)'", js))
    items = re.findall(r"\{id:'([^']+)',(.*?)expect:\{sends:(\d+),reads:(\d+),result:'([^']+)'\}\}", js, re.S)
    require(len(items) == len(found) == js.count("{id:") and
            {item[0] for item in items} == found.keys(), "#9 ID 集合不符")
    for key, body, sends, reads, result in items:
        fixture, ref = CASES[key]
        require(key in notes and f"fixture:'{fixture}'" in body
                and found[key] == (sends, reads, result), "来源不符 " + key)
        pointer = re.search(r"reference:'?(\w+)", body)
        name = pointer.group(1) if pointer else None
        require(aliases.get(name, name) == REFS.get(ref), "指针不符 " + key)
        if ref in REFS:
            require(f"fn {REFS[ref]}(" in tests and REFS[ref] in markdown, "缺测试名 " + key)
    print("固定来源 6 文件符合，未执行其他分支代码")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--sources", action="store_true")
    args = parser.parse_args()
    try:
        overview()
        doc = (HERE / "SCENARIOS.md").read_text(encoding="utf-8")
        cases = matrix(doc)
        results = check(cases)
        for case, (s, r, state) in results.items():
            print(f"{case:16} {s}/{r} {state}")
        negative(cases)
        switch_back()
        if args.sources:
            sources(results, doc)
    except (ValueError, OSError, KeyError, subprocess.CalledProcessError) as exc:
        raise SystemExit(f"检查失败或来源未核对：{exc}")
