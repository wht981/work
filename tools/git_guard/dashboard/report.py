"""Read #122 output as data. Never run, dereference or display supplied evidence."""
import hashlib
import json
from .common import branch_name, caption, decode, epoch, require, sha


def candidate(item):
    require(isinstance(item, dict))
    number = item.get("pr")
    require("pr" in item and (number is None or type(number) is int and number > 0))
    source = item.get("source")
    require(isinstance(source, str) and source.strip())
    return dict(branch=branch_name(item.get("branch")), sha=sha(item.get("sha")),
                source=caption(source, 24), pr=number)


def parse_report(raw):
    data = decode(raw)
    require(isinstance(data, dict) and type(data.get("schemaVersion")) is int and data["schemaVersion"] == 1)
    if "checksum" in data:
        checksum = data.pop("checksum")
        encoded = (json.dumps(data, ensure_ascii=False, indent=2) + "\n").encode()
        require(hashlib.sha256(encoded).hexdigest() == checksum)
    require(data.get("status") in ("passed", "incomplete", "failed", "stale"))
    for key in ("candidates", "checks", "excluded", "evidence"):
        require(isinstance(data.get(key), list))
    items = [candidate(item) for item in data["candidates"]]
    require(len({item["branch"] for item in items}) == len(items))
    checks = []
    for check in data["checks"]:
        require(isinstance(check, dict))
        for key in ("name", "status"):
            require(isinstance(check.get(key), str) and check[key].strip())
        checks.append(dict(name=caption(check["name"]), status=caption(check["status"])))
    epoch(data.get("generatedAt"))
    excluded = []
    for item in data["excluded"]:
        if isinstance(item, dict):
            number = item.get("pr")
            ref = f"PR #{number} " if type(number) is int and number > 0 else ""
            name = item.get("branch")
            excluded.append(ref + (branch_name(name) if name else "?") + " " + caption(item.get("reason", "")))
        else:
            excluded.append(caption(item))
    pending = data.get("pending", [])
    require(isinstance(pending, list))
    evidence = sum(isinstance(item, str) and bool(item.strip()) for item in data["evidence"])
    # One nonempty entry per required #122 step. The compatibility example
    # demonstrates the shape only and cannot confer a successful rehearsal.
    steps = {"architecture", "install", "contract", "build", "cross-module", "regression"}
    steps.update(f"merge-{i+1}" for i in range(len(items)))
    complete = (bool(items) and not pending and len(steps) == len(checks) == evidence == len(data["evidence"])
                and steps == {c["name"] for c in checks} and all(c["status"] == "passed" for c in checks))
    if data["status"] == "passed" and any(key in data for key in ("toolDigest", "treeSha", "trustedTree")):
        complete = complete and sha(data.get("treeSha")) == data.get("trustedTree")
    return dict(generatedAt=data["generatedAt"], baseSha=sha(data.get("baseSha")), candidates=items,
                checks=checks, excluded=excluded, evidence=evidence, declared=data["status"],
                checksComplete=complete, pending=len(pending),
                digest=hashlib.sha256(raw).hexdigest())


def assess(report, base, local, prs, now, hours, trusted):
    if not report:
        return {"status": "unknown", "reason": "未取得 #122 报告"}
    age = now - epoch(report["generatedAt"])
    status, reason = report["declared"], "仅覆盖所列提交和检查"
    if not trusted:
        status, reason = "unknown", "未确认来源或仅有缓存"
    elif not base or age < 0:
        status, reason = "unknown", "缺主线或时间在未来"
    elif age > hours*3600 or base != report["baseSha"] or status == "stale":
        status, reason = "stale", "超时、主线变化或原报告已失效"
    else:
        for item in report["candidates"]:
            name = item["branch"]
            if item["pr"] is not None and item["source"] == "pr":
                current = prs.get(name, {})
                matched = current.get("number") == item["pr"] and current.get("base", base) == base
            elif item["pr"] is None and item["source"] == "local":
                current = local.get(name, {})
                matched = True
            else:
                current, matched = {}, False
            if not current.get("sha"):
                status, reason = "unknown", "候选来源或当前 SHA 未核实"
                break
            if not matched or current["sha"] != item["sha"]:
                status, reason = "stale", "候选版本或 PR 已变化"
                break
        if status == "passed" and not report["checksComplete"]:
            status, reason = "incomplete", "检查或证据不足"
    return dict(report, status=status, reason=reason)
