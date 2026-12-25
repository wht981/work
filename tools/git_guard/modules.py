"""Read-only Rust navigation and architecture checks. Never load code from an inspected tree."""
import json
import posixpath
from pathlib import Path
import re
import sys

from guard import require

TOOLS = "tools/git_guard/"
MAP = TOOLS + "module_map.json"
BUDGET = TOOLS + "module_budget.json"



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


def external_modules(file, code):
    """Yield ordinary external mod files, resolving enclosing inline modules."""
    if not re.search(r"\bmod\s+\w+\s*;", code):
        return
    directory = file.parent if file.name in ("mod.rs", "lib.rs", "main.rs") else file.with_suffix("")
    # Top-level #[path] is relative to the source file. Inside inline modules
    # it follows the module directory. Regular blocks inherit both unchanged.
    stack = [(directory, file.parent, False)]
    text = clean(code)
    for item in ITEM.finditer(text):
        if item[0] == "{":
            stack.append(stack[-1])
        elif item[0] == "}":
            if len(stack) > 1:
                stack.pop()
        elif item["name"]:
            root, path_base, test = stack[-1]
            prefix = text[:item.start()].rstrip()
            override = None
            while prefix.endswith("]"):
                attr = re.search(r"#\[([^\[\]]*)\]$", prefix)
                if not attr:
                    break
                if re.fullmatch(r"\s*cfg\s*\(\s*test\s*\)\s*", attr[1]):
                    test = True
                elif re.fullmatch(r"\s*path\s*=\s*", attr[1]):
                    raw = code[attr.start():attr.end()]
                    literal = re.fullmatch(r'#\[\s*path\s*=\s*"([^"\\]+)"\s*\]', raw)
                    if literal:
                        override = path_base / literal[1]
                prefix = prefix[:attr.start()].rstrip()
            child = root / item["name"]
            if item["body"] == "{":
                stack.append((override or child, override or child, test))
            elif override:
                yield override, test
            else:
                yield child.with_suffix(".rs"), test
                yield child / "mod.rs", test


def rust_tests(files):
    """Prove test-only registration. An unconditional production edge wins."""
    rust = {p for p in files if p.endswith(".rs")}
    parents = {}
    for path in rust:
        for target, test in external_modules(Path(path), files[path]):
            child = posixpath.normpath(target.as_posix())
            if child in rust:
                deps = parents.setdefault(child, set())
                if not test:
                    deps.add(path)
    # Cargo integration tests are standalone targets unless a library imports them.
    tests = {p for p in rust if "/tests/" in p and "/src/" not in p and p not in parents}
    while True:
        reached = {p for p, deps in parents.items() if deps <= tests}
        if reached <= tests:
            return tests
        tests.update(reached)


def production(files):
    tests = rust_tests(files)
    return {p: s for p, s in files.items() if p.endswith(".rs") and p not in tests}


def overruns(files, limits):
    return check_limits(production(files), limits)


def check_limits(implementations, limits):
    return [f"{p} {n} > {limits.get(p, 800)}" for p, code in sorted(implementations.items())
            if (n := size(code)) > limits.get(p, 800)]


def expand_imports(group):
    # Expand outer and nested groups, preserving the base of each leaf.
    stack, path = [], []
    for token in re.findall(r"\w+|[{},]", re.sub(r"\bas\s+\w+", "", group) + ","):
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


# A module changes the meaning of super. A function, impl or block does not.
ITEM = re.compile(r"(?P<vis>\bpub(?:\s*\([^()]*\))?\s*)?\bmod\s+(?P<name>\w+)\s*(?P<body>[;{])"
                  r"|\buse\s+(?P<group>[^;]+);"
                  r"|(?P<direct>\b(?:crate|super)(?:\s*::\s*\w+)+)|[{}]")


def scan(text, level):
    private, refs, test_children = set(), [], set()
    stack = []
    for item in ITEM.finditer(text):
        if item["name"]:
            if not stack and (item["vis"] or "").strip() != "pub":
                private.add(item["name"])
            if not stack and item["body"] == ";" and text[:item.start()].rstrip().endswith("#[cfg(test)]"):
                test_children.add(item["name"])
            if item["body"] == "{":
                stack.append(True)
                level += 1
        elif item[0] == "{":
            stack.append(False)
        elif item[0] == "}":
            if stack and stack.pop():
                level -= 1
        else:
            paths = (expand_imports(item["group"]) if item["group"] else
                     [re.split(r"\s*::\s*", item["direct"])])
            for names in paths:
                if names[0] == "crate":
                    refs.append(names[1:])
                elif names[0] == "super" and names[:level] == ["super"] * level:
                    refs.append(names[level:])
    return private, refs, test_children


def domain_names(files):
    return {p.split("/")[2] for p in files if re.fullmatch(r"core/src/\w+/mod\.rs", p)}


def dependencies(files):
    domains = domain_names(files)
    edges = {d: set() for d in domains}
    scanned = {}
    for path, code in files.items():
        if path.startswith("core/src/") and path.endswith(".rs"):
            part = path.split("/")
            depth = len(part) - 3 + int(part[-1] not in ("lib.rs", "mod.rs"))
            scanned[path] = scan(clean(code), depth)
    internals = {d: scanned[f"core/src/{d}/mod.rs"][0] for d in domains}
    errors = set()
    for path, (_, refs, _) in scanned.items():
        source = path.split("/")[2]
        # A cfg(test) facade test may call back into composition. It must
        # still respect visibility. Never exempt a file by name alone.
        child = path.split("/")[3].removesuffix(".rs") if source in domains else ""
        test_only = source in domains and child in scanned[f"core/src/{source}/mod.rs"][2]
        for chain in refs:
            if not chain or chain[0] not in domains or chain[0] == source:
                continue
            target = chain[0]
            if source in edges and not test_only:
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


def resolve(files, ref):
    # Only navigate to declarations. File alternatives are for code moves
    # across independently deployed branches. Demand exactly one definition.
    paths, _, anchor = ref.partition("#")
    if not anchor:
        require(paths in files, f"索引已失效 {ref}")
        return paths, "", None
    kind, sep, token = anchor.partition(":")
    if not sep:
        kind, token = "fn", anchor
    require(kind in ("fn", "struct") and re.fullmatch(r"\w+", token), f"索引锚点非法 {ref}")
    prefix = r"\bfn\s+" if kind == "fn" else r"(?:\bstruct\s+|\brecord!\s*\(\s*)"
    pattern = re.compile(prefix + re.escape(token) + r"\b")
    hits = []
    for path in paths.split("|"):
        if path in files:
            for match in pattern.finditer(clean(files[path])):
                hits.append((path, token, files[path].count("\n", 0, match.start()) + 1))
    require(len(hits) == 1, f"索引已失效或声明不唯一 {ref}")
    return hits[0]


def validate(index, files, selected=None, *, complete=False):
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
            require(not complete, f"索引没有实际目录 {root}")
            continue  # A synced policy may be ahead of an older task tree.
        for ref in info["read"]:
            resolve(files, ref)
    if complete:
        for domain in sorted(domain_names(files)):
            require(f"core/src/{domain}/" in roots, f"缺少领域索引 {domain}")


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
    if "/" in query:
        parts = path.split("/")
        if len(parts) >= 3 and parts[:2] == ["core", "src"] and parts[2] in domain_names(files):
            require(index[names[0]]["root"] == f"core/src/{parts[2]}/", f"缺少领域索引 {parts[2]}")
    validate(index, files, set() if args[0] == "modules" else names)
    for name in names:
        row = index[name]
        active = any(p.startswith(row["root"]) for p in files)
        print(f"{name} #{row['issue']} {row['root']} · {row['goal']}" + ("" if active else "（本树缺席）"))
        if args[0] == "modules" or not active:
            continue
        for ref in row["read"]:
            path, token, line = resolve(files, ref)
            print("  ", f"{path}:{line} {token}" if token else path)
        import module_guides
        module_guides.show(files, row["root"], query)
        print("  保持不变", row["avoid"])
        print("  接口或语义变化再查", "、".join(row["peers"]))
        print("  验证", row["verify"])
    print("索引供阅读，写入范围以任务记录为准。")


def audit(files, strict=False, details=False):
    index = catalog()
    require((MAP in files) == (BUDGET in files), "缺少配套索引或规模基线")
    if MAP in files:
        candidate = catalog(files[MAP])
        # Tool-only policy fixtures contain the catalog but no product.
        product = "Cargo.toml" in files or any(p.endswith(".rs") for p in files)
        validate(candidate, files, complete=product)
        if not product:
            require(candidate == index, "无产品的快照不能增加索引")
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
    implementations = production(files)
    excess = check_limits(implementations, limits)
    if excess:
        message = "模块规模超限，需审查 " + "、".join(excess)
        require(not strict, message)
        print(message, file=sys.stderr)
    large = functions_count = 0
    for path, code in sorted(implementations.items()):
        count = size(code)
        functions = long_functions(code)
        large += int(count > 500)
        functions_count += len(functions)
        if details and (count > 500 or functions):
            print(f"{path} 实现 {count} 行", "超过 100 行的函数 " + ", ".join(functions) if functions else "")
    if not details and (large or functions_count):
        print(f"规模提示：{large} 个实现文件超过 500 行，{functions_count} 个函数超过 100 行（含测试）。"
              "详见 git work backend --report", file=sys.stderr)
