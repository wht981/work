"""Measure repository source files without running code from the inspected tree."""
import argparse
from pathlib import PurePosixPath
import re

from backend import selected_sources
from guard import exists, require, value
from modules import size, rust_tests

SUFFIXES = {".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts",
            ".css", ".html", ".py", ".sh", ".bash", ".zsh", ".sql", ".swift"}
GENERATED = {"contracts/api.v0.1.d.ts", "contracts/desktop.d.ts"}
LIMITED = {"实现", "工具"}
WARN, LIMIT = 500, 800


def group(path):
    p = PurePosixPath(path)
    if p.suffix not in SUFFIXES:
        return None
    if path in GENERATED:
        return "生成"
    if path.startswith("core/migrations/") and p.suffix == ".sql":
        return "迁移"
    if path.startswith("engineering/p0/"):
        return "原型"
    if path.startswith("tools/api-fixtures/") or path == "ui/fixture.cjs":
        return "样例"
    # An arbitrary suffix is not evidence that a script is test-only.
    if (path in {"contracts/api.test.cjs", "contracts/contract.test.cjs", "tools/quiet/runtime.test.cjs",
                 "ui/check.cjs", "ui/check-anchor.cjs", "ui/check-handoff.cjs", "core/tests/desktop.cjs"}
            or re.fullmatch(r"core/src/\w+/run_tests\.sh", path)
            or re.fullmatch(r"(?:tools/git_guard|design/api/domains/\w+)/test_\w+\.py", path)
            or (p.suffix == ".rs" and "/tests/" in path and "/src/" not in path)):
        return "测试"
    return "工具" if path.startswith(("tools/", "design/", "engineering/", ".github/")) else "实现"


def classify(files):
    tests = rust_tests(files)
    labels = {p: group(p) for p in files}
    for p in files:
        if p.endswith(".rs") and labels[p] in LIMITED | {"测试"}:
            labels[p] = "测试" if p in tests else "实现" if labels[p] == "测试" else labels[p]
    return labels


def measure(files, labels=None):
    labels = labels or classify(files)
    return {p: size(code) if p.endswith(".rs") and labels[p] in LIMITED else len(code.splitlines())
            for p, code in files.items()}


def violations(base, current, labels=None):
    return [f"{path} {lines} > {max(LIMIT, base.get(path, 0))}"
            for path, lines in sorted(current.items())
            if (labels[path] if labels else group(path)) in LIMITED and lines > max(LIMIT, base.get(path, 0))]


def report(current, labels):
    for label in sorted(set(labels.values())):
        rows = sorted(((n, p) for p, n in current.items() if labels[p] == label), reverse=True)
        print(f"{label} {len(rows)} 个，超过 {WARN} 行 {sum(n > WARN for n, _ in rows)} 个，"
              f"超过 {LIMIT} 行 {sum(n > LIMIT for n, _ in rows)} 个")
        for n, path in rows:
            if n > WARN:
                print(f"  {n:5}  {path}")


def check(base, ref, *, details=False):
    # Same-path comparison. Do not let a candidate give itself a larger budget.
    files = selected_sources(ref, (), group)
    labels = classify(files)
    current = measure(files, labels)
    if details:
        report(current, labels)
    costs = {p for p, n in current.items() if n > LIMIT and labels[p] in LIMITED}
    original = selected_sources(base, (), group) if costs else {}
    previous = classify(original)
    before = measure({p: original[p] for p in costs if previous.get(p) in LIMITED}, previous)
    errors = violations(before, current, labels)
    require(not errors, "新增或扩大的超长实现，请按职责拆分或单独审查例外 " + "、".join(errors))
    if not details:
        warnings = [p for p, n in current.items() if n > WARN and labels[p] in LIMITED]
        if warnings:
            print(f"实现及工具超过 {WARN} 行 {len(warnings)} 个，超过 {LIMIT} 行 {len(costs)} 个。"
                  "按职责复核，详见 npm run lint:size -- --report")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--report", action="store_true")
    parser.add_argument("--base", help="确认过的比较基线提交")
    args = parser.parse_args()
    if args.base:
        baseline = value("rev-parse", "--verify", "--end-of-options", args.base + "^{commit}")
    else:
        upstream = "refs/remotes/origin/main" if exists("refs/remotes/origin/main") else "refs/heads/main"
        require(exists(upstream), "缺少主线，请使用 --base 指定已核对的主线提交")
        baseline = value("merge-base", upstream, "HEAD")
    print("规模比较基线", baseline)
    check(baseline, None, details=args.report)
