"""Read-only batch preflight. A ticket binds inputs for drift detection, never authority."""
from hashlib import sha256
import json
from urllib.parse import urlencode

import issues
from dashboard.common import BRANCH, REPO, decode, run
from dashboard.sources import api
from guard import value
from ..inventory.readers import open_prs
from .catalog import VERSION, need
from .impact import select


def ticket(base, key, number, scope):
    # Keep case and the final slash. Scope equality is stricter than overlap detection.
    data = ["work-feature/1", base, key, number, sorted(scope)]
    return key + ":" + sha256(json.dumps(data, separators=(",", ":")).encode()).hexdigest()


def baseline():
    main = value("rev-parse", "refs/heads/main")
    need(main == value("rev-parse", "origin/main") == api("git/ref/heads/main")["object"]["sha"],
         "主线已变化，请先同步 main")
    need(VERSION in ("candidate", main), "请先同步规范")
    return main


def related(key, known):
    """Only search for this stable identifier. Do not fetch an entire issue board."""
    query = urlencode(dict(q=f'repo:{REPO} is:issue in:body "{key}"', per_page=100))
    result = decode(run("gh", "api", "--hostname", "github.com", "search/issues?" + query))
    items = result["items"]
    need(result["incomplete_results"] is False and len(items) == result["total_count"],
         f"{key} 搜索不完整，请核对 GitHub 结果")
    numbers = set(known)
    for row in items:
        need(type(row["number"]) is int and row["number"] > 0 and
             row["repository_url"] == "https://api.github.com/repos/" + REPO, "工单来源不明")
        numbers.add(row["number"])
    return sorted(numbers)


def require_free(numbers):
    for branch in open_prs():
        match = BRANCH.fullmatch(branch)
        need(not match or int(match[1]) not in numbers, f"已有同号 PR，请核实 {branch}")


def prepare(cards, data, lines):
    from conversation import dispatch_key
    need(lines and not data["conflicts"], "请先用 plan 试排并解决同单或写入范围冲突")
    proposals = {}
    for raw in lines:
        label, _, path = raw.partition("=")
        need("@" in label, "正式派工用 编号@工单号=路径")
        proposals.setdefault(label, set()).add(path)
    for label, scope in proposals.items():
        hits = select(cards, scopes=scope)
        need(not hits or label.partition("@")[0] in hits or any(p.startswith("ui/") for p in scope),
             f"{label} 拟写范围与主功能的已登记模块不匹配，请核对派工")
    base = baseline()
    numbers = {data["lines"][label]["issue"] for label in proposals}
    from ..launch import unreserved
    try:
        unreserved(numbers)
        from bot_project import LINES, baseline as require_previous
        import client_wave
        if numbers.intersection(client_wave.LINES):
            client_wave.baseline(base)
        if numbers.intersection(LINES):
            require_previous(base)
    except SystemExit as exc:
        raise ValueError(str(exc)) from exc
    require_free(numbers)
    tickets, links = {}, {}
    for label, scope in proposals.items():
        key, _, raw = label.partition("@")
        n = int(raw)
        try:
            item = issues.live(n)
            issues.available(item)
            need(issues.status(item) == "ready", f"#{n} 不可领取")
            binding = dispatch_key(n, item, key, scope)
            issues.feature_link(item, binding)
        except SystemExit as exc:
            raise ValueError(str(exc)) from exc
        if key not in links:
            links[key] = related(key, cards[key]["issues"])
        if binding:
            tickets[label] = ticket(base, key, n, scope)
    need(base == baseline(), "预检期间主线变化，请重试")
    return dict(data, base=base, tickets=tickets, related=links)
