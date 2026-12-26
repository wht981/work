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


def complete_checks(data, items, evidence):
    """Verify #122's ordered inputs and outputs before dropping raw metadata."""
    steps = data["checks"]
    count = len(items)
    names = [f"merge-{i+1}" for i in range(count)]
    names.extend(("architecture", "install", "contract", "build", "cross-module", "regression"))
    if (not items or data.get("pending") != [] or len(data["evidence"]) != evidence
            or evidence != len(names) or [step["name"] for step in steps] != names
            or any(step["status"] != "passed" for step in steps)):
        return False
    # A content tree can be shared by different merge orders. Follow commit
    # identities and compare evidence as inert text in #122's v1 field order.
    parent = data["baseSha"]
    expected = []
    try:
        tree = sha(data.get("treeSha"))
        commit = sha(data.get("combinationSha"))
        for item, step in zip(items, steps):
            result = sha(step.get("result"))
            if (step.get("left") != parent or step.get("branch") != item["branch"]
                    or step.get("right") != item["sha"] or step.get("paths") != []):
                return False
            expected.append(f"{step['name']} passed branch={item['branch']} left={parent} "
                            f"right={item['sha']} result={result}")
            parent = result
    except ValueError:
        return False
    expected.append(f"architecture passed commit={commit} exitCode=0")
    expected.extend(f"{name} passed exitCode=0 tree={tree}" for name in names[count+1:])
    return (parent == commit == steps[count].get("commit") and data["evidence"] == expected
            and tree == data.get("trustedTree")
            and all(type(step.get("exitCode")) is int and step["exitCode"] == 0 for step in steps[count:])
            and all(step.get("tree") == tree for step in steps[count+1:]))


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
    base = sha(data.get("baseSha"))
    for check in data["checks"]:
        require(isinstance(check, dict))
        for key in ("name", "status"):
            require(isinstance(check.get(key), str) and check[key].strip())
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
    complete = complete_checks(data, items, evidence)
    checks = [dict(name=caption(step["name"]), status=caption(step["status"])) for step in data["checks"]]
    return dict(generatedAt=data["generatedAt"], baseSha=base, candidates=items,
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
            status, reason = "incomplete", "检查、合并提交或证据未能逐项核对，请用新版 #122 重跑"
    return dict(report, status=status, reason=reason)
