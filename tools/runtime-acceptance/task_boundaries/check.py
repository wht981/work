"""Offline C4 source audit. Read the current checkout, never run inspected Rust."""
import argparse
from collections import defaultdict
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools/git_guard"))
import evolution
import module_guides
import modules
from client_wave import LINES
from guard import require

# Match decisions, not calls to a shared predicate. Repeated captures require
# the same fact (or the same point, request and index) throughout a decision.
INPUT = re.compile(
    r"\b(?P<fact>\w+)\.readable&&!(?P=fact)\.revoked&&!(?P=fact)\.version\.trim\(\)\.is_empty\(\)"
)
BINDING = re.compile(
    r"\b(?P<p>\w+)\.delivery_id!=(?P<req>\w+)\.delivery_ids\[(?P<i>\w+)\]"
    r"\|\|(?P=p)\.target_id!=(?P=req)\.target_ids\[(?P=i)\]"
    r"\|\|(?P=p)\.version!=(?P=req)\.versions\[(?P=i)\]"
)
# A public Core method may not introduce execution into proposal/selection
# or review. The B4 dispatch implementation still owns these effects.
EXECUTE = re.compile(
    r"(?:\.|::)\s*(execution_submit_run(?:_for_chat)?|execution_submit_task|"
    r"execution_decide_(?:task_)?grant|"
    r"execution_spend_grant_in_tx|send_registered|register_attempt)\s*\("
)
TEST = re.compile(r"#\[\s*(?:cfg\(test\)|test)\s*\]\s*(?:mod|fn)\s+\w+[^;{]*\{")
FN = re.compile(r"\bfn\s+(\w+)[^;{}]*\{")


def production_text(code):
    text = modules.clean(code)
    for match in TEST.finditer(text):
        end = modules.end_block(text, match.end() - 1)
        if end:
            text = text[:match.start()] + re.sub(r"[^\n]", " ", text[match.start():end]) + text[end:]
    return text


def hits(text):
    for match in EXECUTE.finditer(text):
        yield "execution", match[1], text.count("\n", 0, match.start(1)) + 1
    for fn in FN.finditer(text):
        end = modules.end_block(text, fn.end() - 1)
        require(end, f"无法定位函数结尾 {fn[1]}")
        body = text[fn.end():end]
        # Preserve identifier boundaries while ignoring spacing at punctuation.
        compact = re.sub(r"\s*([.()!&|=\[\]])\s*", r"\1", body)
        for name, pattern in (("input-version", INPUT), ("point-binding", BINDING)):
            for _ in pattern.finditer(compact):
                yield name, fn[1], text.count("\n", 0, fn.start()) + 1


class Snapshot:
    def __init__(self, raw, index):
        self.index = index
        guides = module_guides.guides(raw)
        self.sources = sources = modules.production(raw)
        self.files = {}
        for line in LINES.values():
            if line.name in LINES[333].join:
                paths = sorted(p for p in sources if any(
                    p.startswith(scope) if scope.endswith("/") else p == scope
                    for scope in line.scope))
                require(paths, f"{line.name} 没有可核对的生产文件")
                self.files[line.name] = paths
        selected = {p for paths in self.files.values() for p in paths}
        # Two neighbours outside the wave are needed to contrast callers
        # with the original rule. Never treat the index's peers as an ACL.
        coord = index["coordination"]["root"] + "domain/"
        view = coord + "views/proposals.rs"
        eligibility = index["delivery"]["root"] + "eligibility.rs"
        self.paths = sorted(selected | {view, eligibility})
        self.domains = {path: self.domain(path) for path in self.paths}
        self.entries = {}
        for domain in sorted(set(self.domains.values())):
            refs = index[domain]["read"]
            doc, (entry, counterexample) = guides[index[domain]["root"]]
            self.entries[domain] = dict(
                read=[modules.resolve(sources, ref) for ref in refs if ref.startswith("core/src/")],
                guide=doc, entry=entry, counterexample=counterexample)
        # One definition per original file. Extracting a shared private
        # function or renaming a reader does not introduce another decision.
        self.known = {
            "input-version": {coord + "proposal.rs", coord + "selection.rs", view},
            "point-binding": {eligibility},
        }
        for path in self.paths:
            require(path in sources, f"缺少检查目标 {path}")

    def domain(self, path):
        matches = [name for name, entry in self.index.items()
                   if name != "core" and path.startswith(entry["root"])]
        require(len(matches) == 1, f"模块索引未唯一覆盖 {path}")
        return matches[0]

    def audit(self, overlay=None):
        errors, decisions = [], defaultdict(list)
        remaining = {name: sites.copy() for name, sites in self.known.items()}
        added = set()
        files = {p: s for p, s in self.sources.items()
                 if re.fullmatch(r"core/src/\w+/mod\.rs", p)}
        for path in self.paths:
            text = production_text((overlay or {}).get(path, self.sources[path]))
            files[path] = text
            for name, symbol, line in hits(text):
                site = f"{path}:{line}#{symbol}"
                if name == "execution":
                    if self.domains[path] != "dispatch":
                        errors.append(f"越层执行 {site} 应交给 dispatch")
                    continue
                if path in remaining[name]:
                    remaining[name].remove(path)
                else:
                    added.add(name)
                decisions[name].append(site)
        for name, sites in decisions.items():
            if len(sites) > 1 and name in added:
                errors.append(f"新增重复 {name} " + " ".join(sites))
        try:
            modules.dependencies(files)
        except SystemExit as exc:
            errors.append(str(exc))
        return dict(files=self.files, entries=self.entries, decisions=decisions, errors=errors)


def snapshot(revision=None):
    require(Path.cwd().resolve() == ROOT, "请在仓库根目录运行 C4")
    if revision is not None:
        require(re.fullmatch("[0-9a-f]{40}", revision), "指定完整提交 SHA")
    return Snapshot(evolution.snapshot(revision), modules.catalog())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", help="只读核对本地完整提交 SHA，默认核对工作树")
    revision = parser.parse_args().revision
    report = snapshot(revision).audit()
    report["revision"] = revision or "worktree"
    print(json.dumps(report, ensure_ascii=False, indent=2))
    sys.exit(bool(report["errors"]))
