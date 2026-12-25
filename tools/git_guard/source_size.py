"""Measure repository source files without running code from the inspected tree."""
import argparse
from pathlib import PurePosixPath
import re

from backend import selected_sources
from guard import exists, require, value
from modules import size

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
    if ("tests" in p.parts[:-1] or "__tests__" in p.parts[:-1]
            or re.search(r"(?:^|[_.-])(?:tests?|spec)$", p.stem)
            or (p.suffix == ".py" and p.name.startswith("test_"))
            or re.fullmatch(r"ui/check(?:-\w+)?\.cjs", path)):
        return "测试"
    return "工具" if path.startswith(("tools/", "design/", "engineering/", ".github/")) else "实现"


def measure(files):
    return {p: size(code) if p.endswith(".rs") and group(p) in LIMITED else len(code.splitlines())
            for p, code in files.items()}


def violations(base, current):
    return [f"{path} {lines} > {max(LIMIT, base.get(path, 0))}"
            for path, lines in sorted(current.items())
            if group(path) in LIMITED and lines > max(LIMIT, base.get(path, 0))]


def report(current):
    for label in sorted(set(map(group, current))):
        rows = sorted(((n, p) for p, n in current.items() if group(p) == label), reverse=True)
        print(f"{label} {len(rows)} 个，超过 {WARN} 行 {sum(n > WARN for n, _ in rows)} 个，"
              f"超过 {LIMIT} 行 {sum(n > LIMIT for n, _ in rows)} 个")
        for n, path in rows:
            if n > WARN:
                print(f"  {n:5}  {path}")


def check(base, ref, *, details=False):
    # Same-path comparison. Do not let a candidate give itself a larger budget.
    current = measure(selected_sources(ref, (), group))
    if details:
        report(current)
    costs = {p for p, n in current.items() if n > LIMIT and group(p) in LIMITED}
    before = measure(selected_sources(base, (), costs.__contains__)) if costs else {}
    errors = violations(before, current)
    require(not errors, "新增或扩大的超长实现，请按职责拆分或单独审查例外 " + "、".join(errors))
    if not details:
        warnings = [p for p, n in current.items() if n > WARN and group(p) in LIMITED]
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
