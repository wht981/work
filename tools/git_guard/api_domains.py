"""Validate design declarations as data. Never import or execute another branch."""
import argparse
import json
from pathlib import Path
import re
from graphlib import CycleError, TopologicalSorter

ROOT = "design/api/domains/"
BASE = "9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0"
TREE = "0b16dea77b1b5b8874ccff0cdc9bb1877d9c1b0a"
SOURCE = "design/api/v0.1"
# Issue, module numbers, minimum shared vocabulary. These are design names only.
DOMAINS = {
    "chat": (41, [4, 5], ["Chat", "Message"]),
    "harness": (42, [8], ["Harness", "Session"]),
    "execution": (43, [9, 10], ["Run", "Receipt"]),
    "project": (44, [1, 2, 7], ["Project", "Task"]),
    "coordination": (45, [3, 13], ["Bot"]),
    "files": (46, [6, 15], ["Material"]),
    "delivery": (47, [11, 12], ["Delivery", "Decision"]),
    "events": (48, [14], ["Cursor"]),
}
BRANCHES = {f"research/{v[0]}-api-{d}": d for d, v in DOMAINS.items()}
OWNERS = {name.casefold(): d for d, (_, _, names) in DOMAINS.items() for name in names}
IDENT = re.compile(r"[A-Za-z][A-Za-z0-9_]{0,79}")
PERMISSIONS = {"read": "read", "write": "write", "query": "external_read",
               "dispatch": "execute", "disclose": "disclose", "approve": "approve"}
KEYS = {"domain", "issue", "modules", "baseline", "exports", "imports", "requires"}


def need(ok, why):
    if not ok:
        raise SystemExit("Work API: " + why)


def unique(pairs):
    result = {}
    for key, value in pairs:
        need(key not in result, f"重复键 {key}")
        result[key] = value
    return result


def parse(raw, path):
    need(len(raw) <= 512 * 1024, f"{path} 清单过大")
    try:
        return json.loads(raw.decode("utf8"), object_pairs_hook=unique)
    except (ValueError, UnicodeError, RecursionError) as exc:
        raise SystemExit(f"Work API: {path} JSON 无效 {exc}") from exc


def mapping(obj, where, empty=False):
    need(isinstance(obj, dict) and (empty or obj) and all(IDENT.fullmatch(k) for k in obj),
         f"{where} 需要用标识符作键的对象")
    need(len({k.casefold() for k in obj}) == len(obj), f"{where} 大小写重复")


def symbol(spec, where):
    need(isinstance(spec, dict), f"{where} 声明无效")
    kind = spec.get("kind")
    need(kind in ("object", "event", "action"), f"{where} 未知类别")
    keys = {"kind", "fields"}
    if kind == "action":
        keys.update(("effect", "permission"))
        effect = spec.get("effect")
        need(isinstance(effect, str) and effect in PERMISSIONS and
             spec.get("permission") == PERMISSIONS[effect], f"{where} 操作与权限不符")
    if "states" in spec:
        keys.add("states")
        mapping(spec["states"], where)
        need(all(isinstance(t, str) and t.strip() for t in spec["states"].values()),
             f"{where} 状态必须注明含义")
    need(set(spec) == keys, f"{where} 声明字段错误")
    mapping(spec["fields"], where)
    for k, t in spec["fields"].items():
        need(isinstance(t, str) and re.fullmatch(r"(id|string|integer|boolean|timestamp|number|bytes)(\[\])?\??", t),
             f"{where}.{k} 字段类型无效")


def validate(data, complete=False):
    names, graph, pending = {}, {}, set()
    for d, doc in data.items():
        need(d in DOMAINS and isinstance(doc, dict) and set(doc) == KEYS, f"{d} 清单结构错误")
        issue, modules, minimum = DOMAINS[d]
        need(doc["domain"] == d and doc["issue"] == issue and type(doc["issue"]) is int
             and doc["modules"] == modules and all(type(m) is int for m in doc["modules"]),
             f"{d} 工单或模块归属不符")
        need(doc["baseline"] == BASE, f"{d} 总体稿已变化，须按版本复核")
        exports = doc["exports"]
        mapping(exports, d)
        kinds = set()
        for key, spec in exports.items():
            symbol(spec, f"{d}.{key}")
            code = key.casefold()
            need(code not in names and OWNERS.get(code, d) == d, f"{d}.{key} 重复定义或归属错误")
            names[code] = d
            kinds.add(spec["kind"])
        need(all(k in exports and exports[k]["kind"] == "object" for k in minimum)
             and {"action", "event"} <= kinds, f"{d} 缺少核心对象、操作或事件")
        imports, deps = doc["imports"], doc["requires"]
        mapping(imports, d + ".imports")
        need(isinstance(deps, list) and all(isinstance(x, str) and x in imports for x in deps)
             and len(set(deps)) == len(deps), f"{d} 硬依赖必须来自已声明的引用")
        graph[d] = deps
        for provider, refs in imports.items():
            need(provider in DOMAINS and provider != d, f"{d} 未知或自身引用 {provider}")
            mapping(refs, f"{d} → {provider}")
            for key, spec in refs.items():
                symbol(spec, f"{d} → {provider}.{key}")
                need(OWNERS.get(key.casefold(), provider) == provider,
                     f"{d} → {provider}.{key} 主责错误")
    try:
        tuple(TopologicalSorter(graph).static_order())
    except CycleError as exc:
        raise SystemExit("Work API: 硬依赖环 " + " → ".join(exc.args[1])) from exc
    for d, doc in data.items():
        for provider, refs in doc["imports"].items():
            for key, expected in refs.items():
                path = f"{d} → {provider}.{key}"
                need(names.get(key.casefold(), provider) == provider, f"{path} 声明方错误")
                if provider not in data:
                    pending.add(path)
                    continue
                actual = data[provider]["exports"].get(key)
                need(actual is not None, f"{path} 引用不存在")
                for k, v in expected.items():
                    if k in ("fields", "states"):
                        for field, val in v.items():
                            need(actual.get(k, {}).get(field) == val, f"{path} {k}.{field} 缺失或不一致")
                    else:
                        need(actual.get(k) == v, f"{path} {k} 不一致")
    missing = sorted(DOMAINS.keys() - data.keys())
    need(not complete or not missing, "全域核对缺少 " + ", ".join(missing))
    return sorted(pending)


def snapshot(ref):
    """ref None = working files, empty string = index, otherwise immutable Git tree."""
    from guard import git
    if ref is None:
        if not Path(ROOT).parent.exists():
            return
        paths = git("ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", ROOT.rstrip("/"))
        for raw in set(paths.split(b"\0")) - {b""}:
            p = Path(raw.decode())
            need(not any(q.is_symlink() for q in [p, *p.parents]), f"不接受链接 {p}")
            if p.is_file():
                yield p.as_posix(), p.read_bytes
        return
    entries = (git("ls-tree", "-rz", ref, "--", ROOT.rstrip("/")) if ref else
               git("ls-files", "-sz", "--", ROOT.rstrip("/")))
    for raw in entries.split(b"\0"):
        if raw:
            meta, path = raw.split(b"\t", 1)
            mode, a, b = meta.split()
            need(mode in (b"100644", b"100755") and (bool(ref) or b == b"0"),
                 f"只允许普通文件 {path!r}")
            oid = (b if ref else a).decode()
            yield path.decode(), lambda obj=oid: git("cat-file", "blob", obj)


def collect(ref, only=None):
    docs, paths = {}, set()
    for path, read in snapshot(ref):
        need(path.startswith(ROOT), f"领域根目录异常 {path}")
        domain, sep, name = path[len(ROOT):].partition("/")
        need(sep and domain in DOMAINS, f"未登记领域 {path}")
        if only and domain != only:
            continue
        paths.add(domain)
        if name == "contract.json":
            docs[domain] = parse(read(), path)
    need(paths == docs.keys(), f"缺少 contract.json {sorted(paths - docs.keys())}")
    return docs


def check(ref=None, required=None, peers=False, complete=False):
    from guard import exists, value
    data = collect(ref)
    if required:
        need(required in data, f"{required} 缺少 contract.json")
    if peers:
        for branch, d in BRANCHES.items():
            if d in data or not exists("refs/heads/" + branch):
                continue
            sha = value("rev-parse", "refs/heads/" + branch)
            found = collect(sha, d)
            if found:
                print(f"对照 {d} {sha}")
                data.update(found)
    if data:
        # An unmerged proposal is available by SHA locally, not necessarily on CI.
        if ref is None:
            tree = value("rev-parse", "HEAD:" + SOURCE) if exists("HEAD:" + SOURCE) else None
            need(not value("status", "--porcelain", "--", SOURCE),
                 "总体设计目录有未提交变化，需按来源复核")
        else:
            root = ref or value("write-tree")
            tree = value("rev-parse", root + ":" + SOURCE) if exists(root + ":" + SOURCE) else None
        need(tree is None or tree == TREE, "总体设计目录变化，需统一更新基线并重新核对")
        if peers and tree is None:
            original = "refs/heads/research/38-public-api-design"
            if exists(original):
                need(value("rev-parse", original + ":" + SOURCE) == TREE,
                     "#38 候选内容已有变化，先复核")
            if not exists(BASE + ":" + SOURCE):
                need(not complete, "缺少 #38 来源对象，不能确认全域基线")
                print("待对照 #38 来源对象")
    pending = validate(data, complete)
    if data or peers or complete or __name__ == "__main__":
        print(f"API 设计声明检查通过 {len(data)}/{len(DOMAINS)} 领域")
        for path in pending:
            print("待对照 " + path)
        if len(data) != len(DOMAINS):
            print("尚未覆盖 " + ", ".join(sorted(DOMAINS.keys() - data.keys())))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--peers", action="store_true", help="补读本机其他领域固定分支的提交")
    parser.add_argument("--complete", action="store_true", help="要求八个领域全部到齐")
    options = parser.parse_args()
    check(peers=options.peers, complete=options.complete)
