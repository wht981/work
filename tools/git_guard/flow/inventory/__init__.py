"""Print a read-only inventory or changes since an explicitly supplied observation."""
import argparse
from hashlib import sha256
import json
from pathlib import Path

from dashboard.common import decode, read_file, require
from .graph import collect
from .readers import ERRORS


def encode(data):
    return json.dumps(data, sort_keys=True, ensure_ascii=False, separators=(",", ":"))


def signed(snapshot):
    return dict(snapshot, digest=sha256(encode(snapshot).encode()).hexdigest())


def delta(current, path):
    previous = decode(read_file(path, limit=32 * 1024 * 1024))
    digest = previous.pop("digest")
    require(signed(previous)["digest"] == digest and previous["version"] == 1
            and set(previous) == set(current) and isinstance(previous["rows"], dict))
    changed = {k: row for k, row in current["rows"].items() if previous["rows"].get(k) != row}
    removed = sorted(previous["rows"].keys() - current["rows"].keys())
    if (changed or removed or previous["sources"] != current["sources"]
            or previous["counts"] != current["counts"] or previous["main"] != current["main"]):
        return dict(current, rows=changed, removed=removed, previous=digest)
    return None


def safe(text):
    return text if text.isprintable() else ascii(text)


def report(snapshot):
    def show(value):
        return "?" if value is None else str(value)

    def distance(item):
        return f'+{item["ahead"]}/-{item["behind"]}' if item else "?"

    print(snapshot["observed"], "main", snapshot["main"][:12], encode(snapshot["sources"]))
    print(" ".join(f"{k}={show(v)}" for k, v in snapshot["counts"].items()))
    print("分支  提交  归属  工作树  main  同名远端  上游  远端未覆盖  PR  交接")
    for key, r in snapshot["rows"].items():
        wt = r["tree"]
        state = wt["state"] if wt else "无"
        if wt and wt["ignored"]:
            state += "+忽略"
        absent = r["unpublished"]
        prs = ",".join("#" + str(p["number"]) for p in r["prs"])
        print(safe(key), (r["head"] or r["remoteHead"] or "?")[:10], safe(r["owner"]), state,
              distance(r["mainDelta"]), distance(r["remoteDelta"]), distance(r["upstreamDelta"]),
              len(absent) if absent is not None else "?", prs or "—", r["next"])
    for key in snapshot.get("removed", []):
        print("本轮未见", safe(key))


def command(args):
    parser = argparse.ArgumentParser(prog="git work lifecycle inventory")
    parser.add_argument("--online", action="store_true", help="读取 origin 的 heads 和 GitHub 开放 PR")
    parser.add_argument("--json", action="store_true", help="输出完整证据")
    selectors = parser.add_mutually_exclusive_group()
    selectors.add_argument("--branch", help="只显示指定分支或 detached 行标识")
    selectors.add_argument("--since", type=Path, help="对照之前的完整 JSON，无变化时无输出")
    opts = parser.parse_args(args)
    try:
        snapshot = collect(opts.online)
        if opts.branch is not None:
            if opts.branch not in snapshot["rows"]:
                parser.error("本轮未找到该分支")
            snapshot = dict(snapshot, rows={opts.branch: snapshot["rows"][opts.branch]}, selected=opts.branch)
        elif opts.since:
            snapshot = delta(snapshot, opts.since)
            if snapshot is None:
                return
        if opts.json:
            print(encode(signed(snapshot)))
        else:
            report(snapshot)
    except ERRORS:
        raise SystemExit("无法核实仓库、版本或快照完整性，保留现场重新盘点") from None
