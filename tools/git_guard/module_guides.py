"""Validate module navigation against one Git snapshot. Never execute guide text."""
import re

from guard import exists, git, require
import modules

INDEX = "engineering/modules/README.md"
PREFIX = "core/src/"
HEADING = "## 模块边界"
TRANSITION = {"dispatch", "coordination", "delivery", "events"}


def relevant(path):
    return path == INDEX or (path.startswith(PREFIX) and path.endswith("/README.md"))


def visible(text):
    """Examples in comments or fenced blocks do not register a guide."""
    plain = []
    fence = None
    for line in re.sub(r"<!--.*?-->", "", text, flags=re.S).splitlines():
        stripped = line.strip()
        if fence:
            if stripped.startswith(fence):
                fence = None
        elif stripped.startswith(("```", "~~~")):
            fence = stripped[:3]
        else:
            plain.append(line.rstrip())
    return "\n".join(plain)


def section(text, heading):
    rows = visible(text).splitlines()
    require(rows.count(heading) == 1, f"需要唯一标题 {heading}")
    body = []
    for line in rows[rows.index(heading) + 1:]:
        if line.startswith(("# ", "## ")):
            break
        body.append(line)
    return "\n".join(body)


def anchor(files, domain, ref, test):
    paths, _, symbol = ref.partition("#")
    require(re.fullmatch(r"[a-zA-Z_]\w*", symbol), f"声明缺少函数名 {ref}")
    choices = paths.split("|")
    require(all(re.fullmatch(r"(?:[\w-]+/)*[\w-]+\.rs", p) for p in choices),
            f"需要域内相对路径 {ref}")
    full = "|".join(f"{PREFIX}{domain}/{p}" for p in choices)
    path, _, line = modules.resolve(files, full + "#" + symbol)
    code = modules.clean(files[path])
    declaration = re.search(r"\bfn\s+" + symbol + r"\b", code)
    is_test = bool(re.search(r"#\[test\]\s*(?:#\[[^\]]+\]\s*)*$", code[:declaration.start()]))
    require(is_test == test, f"{ref} 应指向" + (" #[test] 函数" if test else "实现函数"))
    return path, line, symbol


def validate(files, domain, path, body):
    for name in ("稳定约束", "当前实现", "演化条件"):
        lines = re.findall(r"^- " + name + r"[ \t]+(.+)$", body, re.M)
        require(len(lines) == 1 and len(lines[0].strip()) >= 8
                and not re.match(r"(?:TODO|待补|待定)", lines[0].strip(), re.I),
                f"{path} 需要一条具体的「{name}」")
    result = []
    for name in ("入口", "反例"):
        refs = re.findall(r"^- " + name + r" `([^`\n]+)`$", body, re.M)
        require(len(refs) == 1, f"{path} 需要唯一的「{name}」文件与函数")
        try:
            result.append(anchor(files, domain, refs[0], name == "反例"))
        except SystemExit as error:
            raise SystemExit(f"{path} {name}失效，{error}") from None
    return result


def guides(files):
    domains = modules.domain_names(files)
    found = {}
    for name in sorted(domains):
        root = f"{PREFIX}{name}/"
        path = root + "README.md"
        require(files.get(path, "").strip(), f"{path} 缺失")
        if name in TRANSITION and HEADING not in visible(files[path]).splitlines():
            path = INDEX
            body = section(files[path], "## " + name)
        else:
            body = section(files[path], HEADING)
        found[root] = (path, validate(files, name, path, body))
    for path, text in files.items():
        if path.startswith(PREFIX) and path.endswith("/README.md") and path.count("/") > 3:
            domain = path.split("/")[2]
            if domain in domains and HEADING in visible(text).splitlines():
                root = path[:-len("README.md")]
                refs = validate(files, domain, path, section(text, HEADING))
                require(refs[0][0].startswith(root), f"{path} 入口须位于子模块内")
                found[root] = (path, refs)
    for root in found:
        if root.count("/") <= 3:
            continue
        parent = max((r for r in found if root.startswith(r) and r != root), key=len)
        parent_doc = found[parent][0]
        link = root[len(parent):] + "README.md"
        require(parent_doc != INDEX and f"]({link})" in visible(files[parent_doc]),
                f"{parent_doc} 需要链接子模块 {link}")
    return found


def audit(files, ref):
    if INDEX not in files:
        commit = ref or "HEAD"
        if exists(commit + "^{commit}"):
            require(not git("log", "-1", "--format=%H", commit, "--", INDEX),
                    f"不能移除模块演化索引 {INDEX}")
        return {}
    return guides(files)


def show(files, domain, query):
    if INDEX not in files or not domain.startswith(PREFIX) or domain == PREFIX:
        return
    choices = guides(files)
    path = query.removeprefix("./")
    key = max((k for k in choices if (path + "/").startswith(k)), key=len, default=domain)
    if key not in choices:
        return
    doc, (entry, test) = choices[key]
    print("  边界复核", doc, key.split("/")[2] if doc == INDEX else HEADING)
    print(f"  规则入口 {entry[0]}:{entry[1]} · 反例 {test[0]}:{test[1]} {test[2]}")
