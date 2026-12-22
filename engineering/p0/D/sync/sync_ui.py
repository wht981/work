"""Build the #9 design inbox from committed local sources. Python 3.9+."""
import argparse
import html
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
REPORT = HERE.parent / "UI-INBOX.md"
LABELS = {"behavior": "行为", "evidence": "来源自测", "limits": "限制", "candidates": "复用候选"}
FIELDS = {"schema", "id", "kind", "issue", "revision", "entry", "change", "reason",
          "confirmation", *LABELS}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def git(repo, *args):
    result = subprocess.run(["git", "--literal-pathspecs", *args], cwd=repo,
                            capture_output=True, text=True, encoding="utf-8")
    require(not result.returncode, result.stderr.strip() or "找不到来源或版本")
    return result.stdout.rstrip("\n")


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "JSON 存在重复字段")
    return obj


def line(value):
    return isinstance(value, str) and value.strip() and len(value.splitlines()) == 1


def path(value):
    require(line(value) and not set(value.split("/")) & {"", ".", ".."}
            and not any(c in value for c in "\\:`"), "需要相对路径")
    return value


def load_kinds(raw):
    config = json.loads(raw, object_pairs_hook=unique)
    require(isinstance(config, dict) and set(config) == {"schema", "kinds"}
            and type(config["schema"]) is int and config["schema"] == 1
            and isinstance(config["kinds"], dict), "类型配置格式或版本无效")
    kinds = config["kinds"]
    for key, label in kinds.items():
        require(re.fullmatch(r"[a-z][a-z0-9_-]*", key), f"类型标识无效 {key!r}")
        require(line(label) and label.strip() == label and label.isprintable(),
                f"类型 {key} 的名称须为可读的单行文字")
    require(len(set(kinds.values())) == len(kinds), "类型显示名称重复")
    return kinds


def sources(raw, kinds):
    items = json.loads(raw, object_pairs_hook=unique)
    require(isinstance(items, list), "来源清单应为数组")
    ids = set()
    for src in items:
        name = src["id"]
        require(line(name) and re.fullmatch("[A-Za-z][A-Za-z0-9_.-]*", name)
                and name not in ids, "标识重复或无效")
        ids.add(name)
        require(line(src["kind"]) and src["kind"] in kinds,
                f"{name} 引用了未登记类型 {src['kind']}，请先迁移来源或恢复类型")
        require(type(src["issue"]) is int and src["issue"] > 0, "工单无效")
        require(re.fullmatch(r"[a-z]+/%d-[a-z0-9-]+" % src["issue"], src["branch"]),
                "来源分支与工单不符")
        path(src["root"])
        require(isinstance(src["watch"], list) and src["watch"], "未登记实现路径")
        for file in src["watch"]:
            path(file)
    for src in items:
        refs = src["uses"]
        require(isinstance(refs, list) and all(line(ref) for ref in refs)
                and src["id"] not in refs and len(set(refs)) == len(refs),
                f"{src['id']} 复用关系无效、重复或指向自身")
        missing = sorted(set(refs) - ids)
        require(not missing, f"{src['id']} 复用的来源未登记，请先迁移引用 {'、'.join(missing)}")
    return items


def record(repo, sha, file):
    return json.loads(git(repo, "show", sha + ":" + file), object_pairs_hook=unique)


def collect(repo, src, head):
    root = src["root"] + "/"
    file = root + "ui/" + src["id"] + ".json"
    watched = [root + p for p in src["watch"]]
    sha = git(repo, "log", "-1", "--format=%H", head, "--", file)
    require(sha, "尚未提交 " + file)
    data = record(repo, head, file)
    require(isinstance(data, dict) and set(data) == FIELDS and type(data["schema"]) is int
            and data["schema"] == 1 and type(data["issue"]) is int, "记录字段或格式版本错误")
    for k in ("id", "kind", "issue"):
        require(data[k] == src[k], k + " 与来源不符")
    for k in ("revision", "change", "reason"):
        require(line(data[k]), k + " 应为非空单行")
    for k in LABELS:
        require(isinstance(data[k], list) and (data[k] or k == "candidates")
                and all(line(s) for s in data[k]), k + " 需要单行文本列表")
    require(path(data["entry"]) in src["watch"], "入口须在跟踪文件内")
    for p in watched + [file]:
        require(git(repo, "ls-tree", head, "--", p).startswith(("100644 blob ", "100755 blob ")),
                "文件不存在或非常规文件 " + p)
    require(not git(repo, "diff", "--name-only", sha, head, "--", *watched),
            "实现比记录新，请在来源更新契约")
    previous = git(repo, "log", "-2", "--format=%H", head, "--", file).splitlines()
    if len(previous) == 2:
        old = previous[1]
        if git(repo, "diff", "--name-only", old, sha, "--", *watched):
            require(record(repo, old, file)["revision"] != data["revision"], "实现已变，需更换修订号")
    confirmation = data["confirmation"]
    if confirmation is not None:
        require(isinstance(confirmation, dict) and set(confirmation) == {"revision","commit","scope"}
                and confirmation["revision"] == data["revision"] and line(confirmation["scope"])
                and re.fullmatch("[0-9a-f]{40}", confirmation["commit"]), "确认范围或版本不符")
        base = confirmation["commit"]
        git(repo, "merge-base", "--is-ancestor", base, sha)
        old = record(repo, base, file)
        require(all(old.get(k) == data[k] for k in FIELDS - {"confirmation"})
                and not git(repo, "diff", "--name-only", base, sha, "--", *watched),
                "旧确认不能沿用到新内容")
    return data, sha, file


def escape(text):
    return re.sub(r"([\\`*_{}\[\]()|~])", r"\\\1", html.escape(text, quote=False))


def render(repo, registry, kinds):
    rows = ["# UI 设计交接 · 来源快照", "",
            "[设计规范](UI.md) · [同步方式](sync/README.md)", "",
            "按本地提交生成。来源自测和确认范围由来源记录提供，候选仍待复核。"
            "本页不代表全局规范或验收结论。", ""]
    heads = {}
    errors = []
    for src in registry:
        branch = src["branch"]
        try:
            if branch not in heads:
                heads[branch] = git(repo, "rev-parse", "--verify", "refs/heads/" + branch + "^{commit}")
            data, sha, file = collect(repo, src, heads[branch])
        except (KeyError, ValueError, TypeError) as exc:
            errors.append(src["id"] + " · " + str(exc))
            continue
        name = src["id"]
        affected = {name}
        while True:
            more = {s["id"] for s in registry if affected.intersection(s["uses"])} - affected
            if not more:
                break
            affected.update(more)
        users = sorted(affected - {name})
        conf = data["confirmation"]
        status = ("来源记录的局部确认 · " + escape(conf["scope"]) + " · `" + conf["commit"] + "`"
                  if conf else "试验中，未记录本人确认")
        rows += [f"## {name} · {escape(kinds[src['kind']])} · {escape(data['revision'])}", "",
                 f"#{src['issue']} · `{branch}` · `{sha}`", "",
                 f"入口 `{src['root']}/{data['entry']}` · 来源 `{file}`", "",
                 "**" + status + "**", "",
                 "复用 " + ("、".join(src["uses"]) or "无登记") + " · 受影响的其他条目 " +
                 ("、".join(users) or "无登记"), "",
                 "**本轮变化**　" + escape(data["change"]), "",
                 "**原因**　" + escape(data["reason"]), ""]
        for key, label in LABELS.items():
            rows += ["### " + label, ""] + ["- " + escape(v) for v in data[key] or ["无"]] + [""]
    require(not errors, "\n".join(errors))
    if not registry:
        rows += ["当前没有登记的设计对象。", ""]
    return "\n".join(rows)


def sync(repo, manifest, target, mode, wait=0):
    repo = Path(git(repo, "rev-parse", "--show-toplevel"))
    config = manifest.read_text(encoding="utf-8")
    kinds_file = manifest.with_name("kinds.json")
    raw_kinds = kinds_file.read_text(encoding="utf-8")
    kinds = load_kinds(raw_kinds)
    registry = sources(config, kinds)
    if mode == "list":
        for key, label in kinds.items():
            names = [s["id"] for s in registry if s["kind"] == key]
            print(f"{key} · {label} · {len(names)} 项" + (" " + "、".join(names) if names else ""))
        if not kinds:
            print("未启用类型")
        return 0

    def check_config():
        require(kinds_file.read_text(encoding="utf-8") == raw_kinds, "类型配置已变，请重新核对")
        require(manifest.read_text(encoding="utf-8") == config, "登记清单已变，请重新核对")

    deadline = time.monotonic() + wait
    before = target.read_bytes() if target.exists() else None
    branches = sorted({s["branch"] for s in registry})
    last = None
    while True:
        check_config()
        refs = git(repo, "for-each-ref", "--format=%(refname) %(objectname)",
                   *["refs/heads/" + b for b in branches]) if branches else ""
        if refs != last:
            last = refs
            body = render(repo, registry, kinds)
            if before != body.encode("utf-8"):
                break
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not branches:
            break
        time.sleep(min(3, remaining))
    check_config()
    require((target.read_bytes() if target.exists() else None) == before, "快照已被修改，请重新核对")
    if mode == "read":
        print(body, end="")
        return 0
    if target.exists() and target.read_text(encoding="utf-8") == body:
        print("快照与来源一致")
        return 0
    if mode == "check":
        print("有新交付，快照待更新")
        return 1
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=target.parent, delete=False) as tmp:
        tmp.write(body)
    os.replace(tmp.name, target)
    print("已更新 " + target.name)
    return 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    flags = parser.add_mutually_exclusive_group()
    flags.add_argument("--list-kinds", dest="mode", action="store_const", const="list", help="列出已启用类型及其登记对象")
    flags.add_argument("--check", dest="mode", action="store_const", const="check", help="仅核对来源与快照")
    flags.add_argument("--write", dest="mode", action="store_const", const="write", help="仅 #9 更新生成页")
    parser.add_argument("--wait", type=int, default=0, metavar="SECONDS",
                        help="仅本轮等待下一份交付，最长指定秒数")
    parser.set_defaults(mode="read")
    args = parser.parse_args()
    if args.mode == "list" and args.wait:
        parser.error("列出类型无需等待交付")
    if args.wait < 0:
        parser.error("等待时间不能为负数")
    try:
        if args.mode == "write":
            require(git(HERE, "branch", "--show-current") == "p0/9-d-experience",
                    "仅在 #9 工作树生成快照")
        sys.exit(sync(HERE, HERE / "sources.json", REPORT, args.mode, args.wait))
    except (KeyError, TypeError, ValueError, OSError) as error:
        print("同步未完成，保留原快照。%s" % error, file=sys.stderr)
        sys.exit(2)
