"""Read only Git blobs or working files. Never build or resolve candidate dependencies."""
import json
from pathlib import Path
import posixpath
import re
import shutil
import subprocess
import sys

from guard import exists, git, require
import modules
import module_guides

# Production dependency direction. The desktop may assemble real ports later.
EDGES = {"app": {"core", "contracts", "adapters/codex", "runtime/process-pool"},
         "core": {"contracts"}, "contracts": set(), "adapters/codex": {"contracts"},
         "runtime/process-pool": {"contracts"}}
PORTS = {"adapters/codex", "runtime/process-pool"}
ROOTS = (module_guides.INDEX, modules.MAP, modules.BUDGET, "Cargo.toml", "ui", "app", "core", "contracts", "adapters", "runtime")
DATABASE = {"rusqlite", "sqlite", "libsqlite3-sys", "sqlx", "diesel", "sea-orm", "tauri-plugin-sql"}
COMMANDS = {"read", "save", "select_report", "finish"}


def parse_toml(raw):
    try:
        import tomllib
    except ImportError:
        # macOS system Python 3.9 can run the hooks. Use an isolated, newer
        # interpreter only for parsing TOML, without importing candidate code.
        for version in range(15, 10, -1):
            exe = shutil.which(f"python3.{version}")
            if exe:
                result = subprocess.run([exe, "-I", "-S", "-c",
                    "import sys,json,tomllib;json.dump({p:tomllib.loads(s) for p,s in "
                    "json.load(sys.stdin).items()},sys.stdout,default=str)"],
                    input=json.dumps(raw), capture_output=True, text=True)
                require(result.returncode == 0, "Cargo.toml 解析失败，请核对工作区清单")
                return json.loads(result.stdout)
        raise SystemExit("解析 Cargo.toml 需要 PATH 中有 Python 3.11+，不运行候选构建脚本")
    return {p: tomllib.loads(s) for p, s in raw.items()}


ACP = "adapters/acp"


def production_edges(workspace, manifests):
    # Keep the original five-package shape readable for historical snapshots.
    edges = dict(EDGES)
    members = workspace["members"]
    if ACP in members:
        edges[ACP] = set()
        require(not {"patch", "replace"}.intersection(manifests["Cargo.toml"])
                and not {"exclude", "default-members"}.intersection(workspace),
                "ACP 不接受工作区排除或依赖替换")
        package = {"name": "mock-acp", "version": "0.1.0", "edition": "2021",
                   "publish": False, "build": False}
        expected = {"package": package,
                    "dependencies": {"serde": {"workspace": True}, "serde_json": {"workspace": True}}}
        doc = manifests.get(ACP + "/Cargo.toml")
        require(doc == expected and doc["package"]["publish"] is False
                and doc["package"]["build"] is False
                and all(v["workspace"] is True for v in doc["dependencies"].values()),
                "ACP 仅允许离线库和已核定的序列化依赖")
        deps = workspace["dependencies"]
        require(deps["serde_json"] == "1" and deps["serde"] == {"version": "1", "features": ["derive"]},
                "ACP 不允许改写继承的序列化依赖")
    require(isinstance(members, list) and len(members) == len(edges) and set(members) == set(edges),
            "工作区成员改变须同步架构规则与 ADR")
    require(set(manifests) == {"Cargo.toml", *(p + "/Cargo.toml" for p in edges)},
            "产品目录清单缺失或多出未登记的包")
    return edges


def dependencies(manifests):
    workspace = manifests["Cargo.toml"]["workspace"]
    require("package" not in manifests["Cargo.toml"], "根 Cargo.toml 只作工作区")
    edges = production_edges(workspace, manifests)
    names = {manifests[p + "/Cargo.toml"]["package"]["name"]: p for p in edges}
    require(len(names) == len(edges), "包名冲突")
    for src, allowed in edges.items():
        doc = manifests[src + "/Cargo.toml"]
        for table in [doc, *doc.get("target", {}).values()]:
            for kind, deps in table.items():
                if kind.replace("_", "-") not in ("dependencies", "build-dependencies", "dev-dependencies"):
                    continue
                dev = kind.replace("_", "-") == "dev-dependencies"
                for key, spec in deps.items():
                    inherited = isinstance(spec, dict) and spec.get("workspace") is True
                    if inherited:
                        spec = workspace["dependencies"][key]
                    dep = spec if isinstance(spec, dict) else {}
                    package = dep.get("package", key)
                    error = f"{src}/Cargo.toml {kind} → {package}"
                    if "path" in dep:
                        dest = posixpath.normpath(posixpath.join("" if inherited else src, dep["path"]))
                        require(dest in edges and names.get(package) == dest, error + " 路径或包名未登记")
                    else:
                        dest = names.get(package)
                    if dest:
                        test_port = dev and src in ("app", "core") and dest in PORTS
                        require(dest in allowed or test_port, error + " 跨层依赖")
                        require(dev or not package.startswith("mock-"), error + " 模拟包仅用于测试")
                    if not dev:
                        require(src == "core" or package not in DATABASE, error + " 数据库仅归 core")
                        require(src == "app" or not re.match(r"^tauri(?:-|$)", package), error + " 宿主依赖")
                        require(package != "tauri-plugin-shell", error + " 禁止前端直接执行")


def inspect_files(files):
    raw = {p: s for p, s in files.items() if p.split("/")[-1] == "Cargo.toml"}
    if raw:
        require("Cargo.toml" in raw, "缺少根 Cargo.toml")
        try:
            dependencies(parse_toml(raw))
            commands = json.loads(files["contracts/desktop.schema.json"])["commands"]
            security = json.loads(files["app/tauri.conf.json"])["app"]["security"]
            require(security.get("capabilities") == [], "新增 Tauri 能力须先审查")
            csp = security.get("csp") or ""
            connect = [v.split()[1:] for v in csp.split(";") if v.strip().startswith("connect-src")]
            require(connect == [["ipc:", "http://ipc.localhost"]], "WebView 只允许 IPC 连接")
            require(isinstance(commands, dict) and set(commands) == COMMANDS,
                    "桌面 IPC 命令变化，须先审查能力与兼容方案")
        except (KeyError, TypeError, ValueError, AttributeError) as exc:
            raise SystemExit(f"后端清单或桌面契约无效 {exc}") from exc
    else:
        require(not any(p.endswith(".rs") for p in files), "Rust 产品缺少 Cargo.toml")
    for path, source in files.items():
        code = re.sub(r"(?m)^[ \t]*//.*$", "", source)

        def forbid(expr, reason):
            hit = re.search(expr, code)
            if hit:
                line = code.count("\n", 0, hit.start()) + 1
                raise SystemExit(f"Work 后端 {path}:{line} {reason}")

        if path.startswith("ui/"):
            forbid(r"""(?:from\s*|import\s*\(?|require\s*\()\s*['"](?:node:)?(?:child_process|net|fs|sqlite)(?:/|['"])""",
                   "页面不能直接调用 Node 系统模块")
            forbid(r"@tauri-apps/plugin-(?:sql|shell|fs|http)|\b(?:fetch|WebSocket|XMLHttpRequest|EventSource)\s*\(|\bplugin:(?:shell|sql|fs|http)\|",
                   "页面只使用受控 IPC，不能直接操作系统资源或网络")
            for call in re.finditer(r"""\binvoke\s*(?:<[^;()]*?>\s*)?\(\s*['"`]([^'"`]*)""", code):
                require(call[1] in COMMANDS, f"{path} 页面只能调用已登记的桌面命令")
            if path != "ui/main.ts":
                forbid(r"__TAURI(?:__|_INTERNALS__)|@tauri-apps/api/core", "桌面桥接集中到 ui/main.ts")
        elif path.endswith(".rs"):
            if not path.startswith("core/"):
                forbid(r"\b(?:rusqlite|sqlx|diesel|sqlite)\s*::|(?i:\b(?:(?:INSERT(?:\s+OR\s+\w+)?|REPLACE)\s+INTO|DELETE\s+FROM|CREATE\s+TABLE|UPDATE\s+\w+\s+SET|SELECT\s+[^;\n\"]+\s+FROM)\s+\w+)",
                       "SQL 和数据库访问归 core")
            if not path.startswith("runtime/process-pool/"):
                forbid(r"\b(?:std|tokio)\s*::\s*process\s*::\s*(?:Command|\{[^}]*\bCommand)|\bCommand\s*::\s*new\s*\(",
                       "服务进程只由统一进程池启动")
            if path.startswith("app/"):
                forbid(r"#\s*\[\s*tauri\s*::\s*command\b[^\]]*\]\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:async\s+)?fn\s+(?!probe\b)\w+",
                       "产品命令须由共享命令表注册")
                forbid(r"(?:\bfn\s+|(?:\.|::)\s*)(?:dispatch|mock_approve|reconcile|acquire)\s*\(",
                       "宿主只装配，授权与派发归 core")
            if path.startswith("core/"):
                if path == "core/src/lib.rs" and re.search(r"use\s+rusqlite\s*::[^;]*\bConnection\b", code):
                    forbid(r"\bpub\s+(?:use|type|fn)\b[^;{}]*\bConnection\b",
                           "核心公共入口不能导出裸连接")
                forbid(r"\bpub\s+(?:fn\s+\w+[^{};]*->|\w+\s*:)\s*[^{};]*\brusqlite\s*::\s*Connection\b",
                       "不能向外暴露裸数据库连接")


def relevant(path):
    if module_guides.relevant(path):
        return True
    if path in (modules.MAP, modules.BUDGET, "Cargo.toml", "contracts/desktop.schema.json", "app/tauri.conf.json"):
        return True
    if path.startswith("ui/"):
        return bool(re.search(r"\.(?:[jt]sx?|mjs|html)$", path))
    return (path.startswith(("app/", "core/", "contracts/", "adapters/", "runtime/")) and
            (path.endswith("/Cargo.toml") or (path.endswith(".rs") and ("/tests/" not in path or path.startswith("core/src/")))))


def sources(ref=None, *, navigation=False):
    return selected_sources(ref, ROOTS, relevant, navigation)


def selected_sources(ref, roots, include, navigation=False):
    # None = working tree, empty = index, SHA = immutable tree.
    if ref is None:
        paths = git("ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", *roots)
        files = {}
        for raw in paths.split(b"\0"):
            p = raw.decode()
            if include(p) or (navigation and p.endswith(".md")):
                f = Path(p)
                require(not any(x.is_symlink() for x in (f, *f.parents)), f"禁止产品源码链接 {p}")
                if f.is_file():
                    files[p] = "" if not include(p) else f.read_text(encoding="utf-8")
    else:
        entries = (git("ls-tree", "-rz", ref, "--", *roots) if ref else
                   git("ls-files", "--stage", "-z", "--", *roots))
        blobs = {}
        for row in filter(None, entries.split(b"\0")):
            meta, path = row.split(b"\t", 1)
            p = path.decode()
            mode, middle, last = meta.split()
            if not roots and not include(p):
                continue
            require(mode in (b"100644", b"100755"), f"产品目录禁止符号链接或子模块 {p}")
            if include(p):
                blobs[p] = last if ref else middle
        files = {}
        if blobs:
            batch = subprocess.check_output(["git", "cat-file", "--batch"], input=b"\n".join(blobs.values()) + b"\n")
            offset = 0
            for p, oid in blobs.items():
                end = batch.index(b"\n", offset)
                actual, kind, size = batch[offset:end].split()
                require(actual == oid and kind == b"blob", f"无法读取 {p}")
                offset = end + 2 + int(size)
                files[p] = batch[end + 1:offset - 1].decode()
    return files


def check_acp_registration(files, ref, base):
    manifest = ACP + "/Cargo.toml"
    if manifest in files:
        return
    # Compare against the actual range/merge base, not an unrelated current
    # checkout. A committed deletion also has to fail standalone inspection.
    reason = "禁止删除已登记的 ACP 工作区成员"
    if base:
        require(not exists(f"{base}:{manifest}"), reason)
    commit = ref or "HEAD"
    if exists(commit + "^{commit}"):
        require(not git("log", "--full-history", "-1", "--format=%H", commit, "--", manifest), reason)


def check(ref=None, *, base=None, strict=False, details=False):
    files = sources(ref)
    check_acp_registration(files, ref, base)
    if modules.MAP not in files and modules.BUDGET not in files:
        # Policy snapshots can inspect trees predating the first index. Only
        # those histories may omit both files. HEAD covers the index and disk.
        commit = ref or "HEAD"
        if exists(commit + "^{commit}"):
            require(not git("log", "-1", "--format=%H", commit, "--", modules.MAP, modules.BUDGET),
                    "禁止删除模块索引与规模基线")
    inspect_files(files)
    modules.audit(files, strict, details)
    module_guides.audit(files, ref)


if __name__ == "__main__":
    args = sys.argv[1:]
    if args and args[0] == "evolution":
        import evolution
        evolution.main(args[1:])
    elif args and args[0] in ("modules", "context"):
        modules.navigate(sources(navigation=True), args)
    else:
        require(set(args) <= {"--strict", "--report"}, "用 git work backend [modules | evolution | context 查询 | --report | --strict]")
        check(strict="--strict" in args, details="--report" in args)
        print("后端静态检查通过")
