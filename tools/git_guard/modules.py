"""Read-only Rust navigation and architecture checks. Never load code from an inspected tree."""
import json
from itertools import chain as concat
from pathlib import Path
import re
import sys

from guard import require

TOOLS = "tools/git_guard/"
MAP = TOOLS + "module_map.json"
BUDGET = TOOLS + "module_budget.json"
PRIVATE = {"domain", "store", "storage", "time", "port", "actions", "send", "tests"}


def policy(path):
    return Path(__file__).with_name(Path(path).name).read_text(encoding="utf-8")


def unique(items):
    result = {}
    for key, value in items:
        require(key not in result, f"索引重复 {key}")
        result[key] = value
    return result


def catalog(raw=None):
    return json.loads(policy(MAP) if raw is None else raw, object_pairs_hook=unique)


# Mask ordinary comments, quoted strings, raw strings and character delimiters.
# Preserve line offsets. This is a source heuristic, not Rust name resolution.
LITERALS = re.compile(r'//[^\n]*|/\*.*?\*/|\br(?P<hash>\#*)".*?"(?P=hash)|'
                      r'"(?:[^"\\]|\\.)*"|\'(?:[^\'\\\n]|\\.)\'', re.S)


def clean(code):
    return LITERALS.sub(lambda match: re.sub(r"[^\n]", " ", match[0]), code)


def end_block(text, start):
    depth = 0
    for brace in re.compile(r"[{}]").finditer(text, start):
        depth += 1 if brace[0] == "{" else -1
        if depth == 0:
            return brace.end()
    return None


def size(code):
    text = clean(code)
    # Discount complete test items, not everything following the first test.
    lines = set()
    for item in re.finditer(r"(?m)^[ \t]*#\[(?:cfg\(test\)|test)\]\s*(?:mod|fn)\s+\w+[^;{]*\{", text):
        end = end_block(text, item.end() - 1)
        if end and not text[end:].partition("\n")[0].strip():
            lines.update(range(text.count("\n", 0, item.start()), text.count("\n", 0, end) + 1))
    return len(code.splitlines()) - len(lines)


def long_functions(code):
    text = clean(code)
    found = []
    for fn in re.finditer(r"\bfn\s+(\w+)[^;{}]*\{", text):
        end = end_block(text, fn.end() - 1)
        if end and text.count("\n", fn.start(), end) >= 100:
            found.append(fn[1])
    return found


def budget_change(base, candidate):
    for path, limit in candidate.items():
        require(type(limit) is int and 800 < limit <= base.get(path, 800), f"禁止新增或扩大规模基线 {path}")


def production(files):
    return {p: s for p, s in files.items() if p.endswith(".rs") and "/tests/" not in p
            and not re.search(r"/(?:\w+_)?tests?\.rs$", p)}


def overruns(files, limits):
    return [f"{p} {n} > {limits.get(p, 800)}" for p, code in sorted(production(files).items())
            if (n := size(code)) > limits.get(p, 800)]


def imports(text):
    # Expand nested use groups so crate::{chat::A, dispatch::{...}} is visible.
    for item in re.finditer(r"\buse\s+((?:crate|super)\s*::[^;]+);", text):
        stack, path = [], []
        for token in re.findall(r"\w+|[{},]", re.sub(r"\bas\s+\w+", "", item[1]) + ","):
            if token == "{":
                stack.append(path)
                path = []
            elif token in ",}":
                if path:
                    yield sum(stack, []) + path
                path = []
                if token == "}" and stack:
                    stack.pop()
            else:
                path.append(token)


def dependencies(files):
    domains = {p.split("/")[2] for p in files if re.match(r"core/src/\w+/mod\.rs$", p)}
    edges = {d: set() for d in domains}
    internals = {name: PRIVATE | set(re.findall(r"(?m)^\s*mod\s+(\w+)",
                 clean(files[f"core/src/{name}/mod.rs"]))) for name in domains}
    errors = set()
    for path, code in files.items():
        part = path.split("/")
        if not path.startswith("core/src/") or not path.endswith(".rs"):
            continue
        source = part[2]
        text = clean(code)
        direct = (re.split(r"\s*::\s*", hit[0]) for hit in
                  re.finditer(r"\b(?:crate|super)(?:\s*::\s*\w+)+", text))
        for names in concat(direct, imports(text)):
            levels = 0
            if names[0] == "crate":
                levels = 1
            else:
                while levels < len(names) and names[levels] == "super":
                    levels += 1
                if levels != len(part) - 3 + int(part[-1] != "mod.rs"):
                    continue
            chain = names[levels:]
            if not chain or chain[0] not in domains or chain[0] == source:
                continue
            target = chain[0]
            if source in edges:
                edges[source].add(target)
            if len(chain) > 1 and chain[1] in internals[target]:
                errors.add(f"{path} 访问 {target} 私有实现 {chain[1]}，请走公开入口")

    done = set()

    def walk(node, trail):
        require(node not in trail, "领域循环依赖 " + " → ".join(trail + [node]))
        if node not in done:
            for dest in sorted(edges[node]):
                walk(dest, trail + [node])
            done.add(node)

    for node in sorted(edges):
        walk(node, [])
    require(not errors, "\n".join(sorted(errors)))
    return edges


def validate(index, files, selected=None):
    require(isinstance(index, dict) and index, "模块索引为空")
    roots = set()
    for name, info in index.items():
        require(isinstance(info, dict) and isinstance(info.get("issue"), int)
                and all(isinstance(info.get(k), str) and info[k] for k in ("root", "goal", "avoid", "verify"))
                and all(isinstance(info.get(k), list) and all(isinstance(v, str) and v for v in info[k])
                        for k in ("keywords", "read", "peers")) and info["keywords"] and info["read"],
                f"模块索引缺项 {name}")
        root = info["root"]
        require(root not in roots and root.endswith("/") and ".." not in root, f"索引重复或非法目录 {root}")
        roots.add(root)
        require(set(info["peers"]) <= index.keys(), f"索引引用未知模块 {name}")
        require(any(ref.startswith(root) for ref in info["read"]), f"{name} 索引没有本域入口")
        if selected is not None and name not in selected:
            continue
        if not any(p.startswith(root) for p in files):
            continue  # A synced policy may be ahead of the task tree.
        for ref in info["read"]:
            path, _, token = ref.partition("#")
            require(path in files and (not token or re.search(r"\b" + re.escape(token) + r"\b",
                                                              clean(files[path]))),
                    f"{name} 索引已失效 {ref}")


def select(index, query):
    q = query.strip().lower().removeprefix("./")
    require(q and ".." not in q and not q.startswith("/"), "未找到有效模块请求")
    if q in index:
        return [q]
    if "/" in q:
        hits = [key for key, row in index.items() if (q + "/").startswith(row["root"])]
        require(hits, "未找到该目录，请用 modules 查看范围")
        return [max(hits, key=lambda key: len(index[key]["root"]))]
    hits = [name for name, row in index.items() if any(word in q for word in row["keywords"])]
    require(hits, "未找到对应模块，请查 git work backend modules 后给出模块名或路径")
    return hits


def navigate(files, args):
    index = catalog()
    require(args and ((args[0] == "modules" and len(args) == 1) or
                      (args[0] == "context" and len(args) > 1)),
            "用 git work backend modules 或 git work backend context 任务或路径")
    query = " ".join(args[1:]).strip()
    if args[0] == "context" and "/" in query:
        path = query.removeprefix("./")
        require(path in files or any(p.startswith(path.rstrip("/") + "/") for p in files), "未找到该路径")
    names = index if args[0] == "modules" else select(index, query)
    validate(index, files, set() if args[0] == "modules" else names)
    for name in names:
        row = index[name]
        active = any(p.startswith(row["root"]) for p in files)
        print(f"{name} #{row['issue']} {row['root']} · {row['goal']}" + ("" if active else "（本树缺席）"))
        if args[0] == "modules" or not active:
            continue
        for ref in row["read"]:
            path, _, token = ref.partition("#")
            if token:
                hit = re.search(r"\b" + re.escape(token) + r"\b", clean(files[path]))
                print("  ", path + ":" + str(files[path].count("\n", 0, hit.start()) + 1), token)
            else:
                print("  ", path)
        print("  保持不变", row["avoid"])
        print("  接口或语义变化再查", "、".join(row["peers"]))
        print("  验证", row["verify"])
    print("索引供阅读，写入范围以任务记录为准。")


def audit(files, strict=False, details=False):
    index = catalog()
    require((MAP in files) == (BUDGET in files), "缺少配套索引或规模基线")
    if MAP in files:
        candidate = catalog(files[MAP])
        validate(candidate, files)
        for name, row in index.items():
            if any(p.startswith(row["root"]) for p in files):
                require(name in candidate and candidate[name]["root"] == row["root"],
                        f"缺少已有模块索引 {name}")
    # Historical tasks without metadata still receive dependency and size checks.
    # A newer snapshot must not fail an old branch for symbols added later.
    dependencies(files)
    limits = json.loads(policy(BUDGET), object_pairs_hook=unique)
    budget_change(limits, limits)
    if BUDGET in files:
        candidate_limits = json.loads(files[BUDGET], object_pairs_hook=unique)
        budget_change(limits, candidate_limits)
        limits = candidate_limits
    excess = overruns(files, limits)
    if excess:
        message = "模块规模超限，需审查 " + "、".join(excess)
        require(not strict, message)
        print(message, file=sys.stderr)
    large = functions_count = 0
    for path, code in sorted(production(files).items()):
        count = size(code)
        functions = long_functions(code)
        large += int(count > 500)
        functions_count += len(functions)
        if details and (count > 500 or functions):
            print(f"{path} 实现 {count} 行", "超过 100 行的函数 " + ", ".join(functions) if functions else "")
    if not details and (large or functions_count):
        print(f"规模提示：{large} 个实现文件超过 500 行，{functions_count} 个函数超过 100 行（含测试）。"
              "详见 git work backend --report", file=sys.stderr)
