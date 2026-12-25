"""Review changes in the nine core domains, including documented submodules."""
import argparse
from collections import Counter
from itertools import combinations
import re

from guard import exists, git, require, value
from module_guides import HEADING, INDEX, PREFIX, TRANSITION, audit, visible
import modules

CHOICES = ("保留", "拆分", "合并", "重划", "登记债务")
PUBLIC = re.compile(r"\bpub\s+(?:(?:async|unsafe|const)\s+)*(?:fn|struct|enum|trait|type|mod)\s+(\w+)")


def snapshot(ref):
    from backend import selected_sources
    return selected_sources(ref, ("core/src", INDEX),
                            lambda p: p == INDEX or p.endswith((".rs", "/README.md")))


def areas(old, new):
    roots = {PREFIX + name + "/" for name in modules.domain_names(old) | modules.domain_names(new)}
    for p in old.keys() | new.keys():
        if p.endswith("/README.md") and p.startswith(PREFIX):
            if any(HEADING in visible(tree.get(p, "")).splitlines() for tree in (old, new)):
                roots.add(p[:-len("README.md")])
    return roots


def history(ref, touched, limit=20):
    """Bound work per run. Never invoke Git with a title or a path as an option."""
    counts = Counter()
    growth = Counter()
    revisions = value("rev-list", "--first-parent", f"--max-count={limit}", ref, "--", PREFIX).splitlines()
    for sha in revisions:
        raw = git("diff-tree", "--root", "--no-commit-id", "--numstat", "-r", "-z",
                  "--no-renames", *([sha + "^", sha] if exists(sha + "^") else [sha]), "--", PREFIX)
        present = set()
        for record in filter(None, raw.split(b"\0")):
            added, removed, path = record.decode().split("\t", 2)
            if path.endswith(".rs") and "/tests/" not in path and not path.endswith("/tests.rs"):
                present.add(path)
                if path in touched and added.isdigit() and int(added) > int(removed):
                    growth[path] += 1
        # A mass rename or import is not evidence for a file pair.
        if 1 < len(present) <= 12:
            counts.update(pair for pair in combinations(sorted(present), 2) if touched.intersection(pair))
    return counts, growth, len(revisions)


def analyze(old, new, recent=None):
    before, after = modules.production(old), modules.production(new)
    paths = before.keys() | after.keys()
    changed = {p for p in paths if before.get(p) != after.get(p)}
    roots = sorted(r for r in areas(old, new) if any(p.startswith(r) for p in changed))
    if not roots:
        return {}
    report = {r: [] for r in roots}
    deps_old, deps_new = modules.dependencies(old), modules.dependencies(new)
    domains = {r.split("/")[2] for r in roots}
    for root, warnings in report.items():
        domain = root.split("/")[2]
        touched = sorted(p for p in changed if p.startswith(root))
        delta = sum(modules.size(after.get(p, "")) - modules.size(before.get(p, "")) for p in touched)
        if delta >= 100:
            warnings.append(f"实现净增 {delta} 行")
        def exported(tree):
            return Counter(name for p in touched for name in PUBLIC.findall(modules.clean(tree.get(p, ""))))
        gained = exported(after) - exported(before)
        if gained:
            warnings.append(f"新增公开声明 {sum(gained.values())} 个（含私有模块内 pub）")
        if root.count("/") == 3:
            deps = deps_new.get(domain, set()) - deps_old.get(domain, set())
            if deps:
                warnings.append("新增依赖 " + "、".join(sorted(deps)))
            if len(domains) > 1:
                warnings.append("跨域修改 " + "、".join(sorted(domains)))
        if recent:
            pairs, growth, _ = recent
            for pair, n in pairs.most_common():
                if n >= 3 and any(p.startswith(root) for p in pair):
                    warnings.append(f"反复同改 {n} 次 " + " + ".join(pair))
                    break
            repeated = [p for p in touched if growth[p] >= 3]
            if repeated:
                warnings.append("多次增长 " + repeated[0])
    return report


def check_answers(entries, domains):
    answers = set()
    for entry in entries:
        require(isinstance(entry, str), "边界记录须为单行文本")
        name, _, reason = entry.partition("=")
        action, _, evidence = reason.partition(" ")
        require(name in domains and name not in answers and action in CHOICES
                and len(evidence.strip()) >= 8 and not re.search(r"[\r\n]", entry),
                "每域一次 --boundary '域名=保留 理由及反例'，可选 " + "、".join(CHOICES))
        answers.add(name)
    missing = domains - answers
    require(not missing, "缺少模块边界复核 " + "、".join(sorted(missing)) +
            "。运行 git work backend evolution，finish 时逐域添加 --boundary '域名=保留 理由及反例'")


def enforce(task, base, head):
    # The actual common ancestor, not a self-reported date, controls activation.
    if not exists(f"{base}:{INDEX}"):
        return
    old, new = snapshot(base), snapshot(head)
    require(INDEX in new, "不能移除模块演化索引")
    audit(new, head)
    for path, body in old.items():
        if path.endswith("/README.md") and path.count("/") > 3 and HEADING in visible(body).splitlines():
            directory = path[:-len("README.md")]
            if any(p.startswith(directory) and p.endswith(".rs") for p in new):
                require(HEADING in visible(new.get(path, "")).splitlines(),
                        f"{path} 仍有实现，移除说明需同步调整子模块")
    for name in TRANSITION:
        path = f"{PREFIX}{name}/README.md"
        if path in new and HEADING in visible(old.get(path, "")).splitlines():
            require(HEADING in visible(new[path]).splitlines(), f"{path} 不得退回过渡说明")
    changes = analyze(old, new)
    answers = task.get("boundary", [])
    require(isinstance(answers, list), "边界复核须为列表")
    check_answers(answers, {root.split("/")[2] for root in changes})


def main(argv):
    parser = argparse.ArgumentParser(prog="git work backend evolution")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--base", help="与指定提交比较工作树")
    group.add_argument("--daily", action="store_true", help="只读扫描主线最近 24 小时")
    parser.add_argument("--head", help="只读指定提交，默认含未提交内容")
    args = parser.parse_args(argv)
    require(not (args.daily and args.head), "--daily 只查主线")
    def commit(ref):
        return value("rev-parse", "--verify", "--end-of-options", ref + "^{commit}")
    head = commit(args.head) if args.head else None
    mainline = "origin/main" if exists("refs/remotes/origin/main") else "refs/heads/main"
    if args.daily:
        head = commit(mainline)
        recent = value("rev-list", "--since=24.hours.ago", "--first-parent", head, "--", PREFIX).splitlines()
        if not recent:
            return
        base = value("rev-parse", recent[-1] + "^") if exists(recent[-1] + "^") else None
    else:
        base = commit(args.base) if args.base else value("merge-base", mainline, head or "HEAD")
    old, new = snapshot(base) if base else {}, snapshot(head)
    guides = audit(new, head)
    before, after = modules.production(old), modules.production(new)
    touched = {p for p in before.keys() | after.keys() if before.get(p) != after.get(p)}
    stats = history(head or "HEAD", touched) if touched else None
    changes = analyze(old, new, stats)
    if not args.daily:
        print(f"已核对 {len(guides)} 份模块边界" if guides else "旧树未登记模块边界")
        if stats:
            print(f"参考 {stats[2]} 次核心提交" + ("，历史不足" if stats[2] < 3 else ""))
    for root, warnings in changes.items():
        if not args.daily or warnings:
            print(root, " · ".join(warnings) or "核对新职责与失败路径，可沿用原结构")
