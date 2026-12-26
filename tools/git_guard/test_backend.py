import json
import unittest
from backend import inspect_files, EDGES, COMMANDS
from guard import check_path
from lifecycle import schema


def product():
    root = '[workspace]\nmembers=' + json.dumps(list(EDGES)) + '''
[workspace.dependencies]
port={package="mock-codex",path="adapters/codex"}
data={package="rusqlite",version="0.38"}
'''
    files = {"Cargo.toml": root, "contracts/desktop.schema.json": json.dumps(
        {"commands": dict.fromkeys(COMMANDS)}), "app/tauri.conf.json": json.dumps(
        {"app": {"security": {"capabilities": [], "csp": "default-src 'self'; connect-src ipc: http://ipc.localhost;"}}})}
    for path, name in zip(EDGES, ["desktop", "records", "handoff", "mock-codex", "mock-pool"]):
        files[path + "/Cargo.toml"] = f'[package]\nname="{name}"\n'
    files["app/Cargo.toml"] += '[dependencies]\nrecords={path="../core"}\n'
    files["core/Cargo.toml"] += '[dependencies]\ndata.workspace=true\n[dev-dependencies]\nport.workspace=true\n'
    return files


def acp_product():
    manifest = "adapters/acp/Cargo.toml"
    files = product()
    root = files["Cargo.toml"]
    six = root.replace('"]', '","adapters/acp"]', 1) + (
        'serde={version="1",features=["derive"]}\nserde_json="1"\n')
    acp = ('[package]\nname="mock-acp"\nversion="0.1.0"\nedition="2021"\n'
           'publish=false\nbuild=false\n[dependencies]\nserde.workspace=true\nserde_json.workspace=true\n')
    return {**files, "Cargo.toml": six, manifest: acp}


class Backend(unittest.TestCase):
    def test_local_desktop(self):
        inspect_files({})
        files = product()
        files.update({"ui/main.ts": "window.__TAURI__.core.invoke<Commands[K][1]>(command, args); invoke<void>('read')",
                      "app/src/mac.rs": "// rusqlite::Connection\nrecords::Core::open(path)",
                      "core/src/lib.rs": "pub struct Core { db: rusqlite::Connection }",
                      "runtime/process-pool/src/lib.rs": "std::process::Command::new(name)"})
        inspect_files(files)

    def test_cargo_production_edges(self):
        for path, entry in [
            ("app", "data.workspace=true"),
            ("app", "port.workspace=true"),
            ("app", '''[target.'cfg(unix)'.build-dependencies]
alias={package="sqlx",version="1"}'''),
            ("core", '[target.unix.dependencies]\nport.workspace=true'),
            ("contracts", '[dependencies.records]\npath="../core"'),
            ("adapters/codex", '[dependencies]\np={package="mock-pool",path="../../runtime/process-pool"}'),
            ("runtime/process-pool", '[dependencies]\nport.workspace=true'),
            ("core", '[build-dependencies]\ntauri="2"'),
        ]:
            files = product()
            files[path + "/Cargo.toml"] += entry
            with self.subTest(entry=entry), self.assertRaisesRegex(SystemExit, "数据库|跨层|宿主依赖|模拟包"):
                inspect_files(files)

    def test_acp_transition_is_an_exact_allowlist(self):
        files = product()
        inspect_files(files)
        candidate = acp_product()
        manifest = "adapters/acp/Cargo.toml"
        root, six, acp = files["Cargo.toml"], candidate["Cargo.toml"], candidate[manifest]
        inspect_files(candidate)
        for directory in EDGES:
            bad = dict(candidate)
            del bad[directory + "/Cargo.toml"]
            with self.subTest(missing=directory), self.assertRaises(SystemExit):
                inspect_files(bad)
        for change in (
            {"Cargo.toml": root}, {"Cargo.toml": six.replace('"core",', '')},
            {"Cargo.toml": six.replace('"core",', '"core","core",')},
            {"Cargo.toml": six.replace('"core",', '"core","adapters/extra",'),
             "adapters/extra/Cargo.toml": acp.replace("mock-acp", "extra")},
            {"Cargo.toml": six.replace("[workspace]", '[workspace]\nexclude=["core"]')},
            {"Cargo.toml": six + '[patch.crates-io]\nserde_json={path="core"}'},
            {"Cargo.toml": six.replace('serde_json="1"', 'serde_json={package="mock-pool",path="runtime/process-pool"}')},
            {manifest: acp.replace("mock-acp", "vendor")}, {manifest: acp.replace("build=false", "build=true")},
            {manifest: acp + 'extra="1"'}, {manifest: acp + '[target.unix.build-dependencies]\ndata.workspace=true'},
            {manifest: acp + '[dev-dependencies]\np={package="records",path="../../core"}'},
            {"app/Cargo.toml": files["app/Cargo.toml"] + '[dev-dependencies]\np={package="mock-acp",path="../adapters/acp"}'},
            {"core/Cargo.toml": files["core/Cargo.toml"] + 'p={package="mock-acp",path="../adapters/acp"}'},
            {"adapters/acp/src/lib.rs": "std::process::Command::new(name)"},
            {"adapters/acp/src/lib.rs": "rusqlite::Connection"},
        ):
            with self.subTest(change=change), self.assertRaises(SystemExit):
                inspect_files({**candidate, **change})
        with self.assertRaises(SystemExit):
            inspect_files({**files, "Cargo.toml": six})

    def test_entry_points(self):
        for path, code in [
            ("ui/main.ts", "invoke('dispatch')"),
            ("ui/main.ts", "window.__TAURI__.core.invoke<void>('dispatch_task', {})"),
            ("ui/main.ts", "invoke<void>('dispatch', {})"), ("ui/view.js", "window.__TAURI__.core.invoke('read')"),
            ("ui/view.ts", "fetch(url)"), ("ui/view.ts", 'import { exec } from "node:child_process"'),
            ("contracts/desktop.schema.json", '{"commands":{"approve":{}}}'),
            ("app/tauri.conf.json", '{"app":{"security":{"capabilities":["shell"]}}}'),
            ("app/src/mac.rs", "#[tauri::command]\nasync fn execute() {}"),
            ("app/src/mac.rs", '#[tauri::command(rename_all = "snake_case")] fn dispatch_task() {}'),
            ("app/src/mac.rs", "#[tauri::command] pub(crate) fn execute() {}"),
            ("app/src/lib.rs", "records::dispatch(r)"),
            ("app/src/lib.rs", 'db.execute("INSERT OR REPLACE INTO grants VALUES(1)")'),
            ("app/src/lib.rs", 'db.execute("UPDATE grants SET spent=1")'),
            ("app/src/lib.rs", "gate.dispatch(r, now)"), ("app/src/mac.rs", "rusqlite::Connection"),
            ("adapters/codex/src/lib.rs", "use std::process::Command;"),
            ("core/src/lib.rs", "pub fn open() -> Result<rusqlite::Connection> {}"),
            ("core/src/lib.rs", "use rusqlite::Connection; pub fn open() -> Result<Connection> {}"),
        ]:
            with self.subTest(code=code), self.assertRaises(SystemExit):
                inspect_files({**product(), path: code})

    def test_pool_ownership_and_prior_plan(self):
        old = dict(branch="docs/26-pool-plan", issue=26, owner="plan", goal="plan", acceptance="plan",
                   base="1"*40, scope=["engineering/DELIVERY.md"], depends=[], status="active")
        schema(old, old["branch"], archived=True)
        with self.assertRaises(SystemExit):
            schema(old, old["branch"])
        check_path("feature/26-process-pool", "runtime/process-pool/src/lib.rs")
        with self.assertRaises(SystemExit):
            check_path("feature/26-process-pool-next", "adapters/codex/src/lib.rs")

    def test_older_worktree_uses_shared_doc_but_cannot_delete_one(self):
        from pathlib import Path
        from unittest.mock import patch
        from quality import check_policy_files
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp).resolve()
            root = tmp / "work-policy" / ("a" * 40)
            root.mkdir(parents=True)
            (root / "new.md").write_text("rules")
            files = [Path(".codex/hooks.json")]
            with patch("sync.DOCS", ("new.md",)), patch("sync.common", return_value=Path(tmp)), \
                 patch("quality.__file__", str(root / "tools/git_guard/quality.py")), \
                 patch("quality.exists", return_value=False) as tracked, \
                 patch.object(Path, "is_file", return_value=True):
                check_policy_files(files)
                tracked.return_value = True
                with self.assertRaisesRegex(SystemExit, "缺少规范"):
                    check_policy_files(files)
                tracked.return_value = False
                with patch("quality.__file__", str(Path(tmp) / "tools/git_guard/quality.py")), \
                     self.assertRaisesRegex(SystemExit, "缺少规范"):
                    check_policy_files(files)


class AcpHistory(unittest.TestCase):
    """Use a private index even when launched by a linked worktree's Git alias."""

    def setUp(self):
        import os
        from pathlib import Path
        import tempfile
        from unittest.mock import patch
        from guard import git
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        env = {k: v for k, v in os.environ.items()
               if not k.startswith("GIT_") and k not in {"CODEX_THREAD_ID", "WORK_KIMI_ID"}}
        env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        clean = patch.dict(os.environ, env, clear=True)
        clean.start()
        self.addCleanup(clean.stop)
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(tmp.name)
        git("init", "--template=", "-q", "-b", "main")
        git("config", "user.name", "Fixture")
        git("config", "user.email", "test@example.invalid")
        self.branch = "chore/999-acp-test"
        self.path = "adapters/acp/Cargo.toml"

    def stage(self, files, base=None):
        from pathlib import Path
        from guard import git
        from lifecycle import record
        Path(self.path).unlink(missing_ok=True)
        for name, body in files.items():
            path = Path(name)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(body)
        if base:
            task = dict(branch=self.branch, issue=999, base=base, depends=[], owner="fixture",
                        status="ready", goal="test", acceptance="test", evidence="test", risks="none",
                        next="review", scope=["Cargo.toml", "adapters/acp/"])
            path = Path(record(self.branch))
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps(task))
        git("add", "-A")

    def snapshot(self):
        from guard import git, value
        git("commit", "-qm", "test(acp): fixture", "-m", "Refs #999")
        return value("rev-parse", "HEAD")

    def test_registration_is_one_way_without_breaking_historical_checks(self):
        from guard import check_range, git, main
        from backend import check
        self.stage(product())
        old = self.snapshot()
        self.stage(acp_product())
        six = self.snapshot()
        check(six)
        git("switch", "-qc", self.branch)
        self.stage(product(), six)
        for ref in (None, ""):
            with self.subTest(ref=ref), self.assertRaisesRegex(SystemExit, "ACP"):
                check(ref)
        # Caller leaves the six valid packages on disk, stages the rollback.
        git("restore", "--source=HEAD", "--worktree", "--", "Cargo.toml", self.path)
        check()
        with self.subTest(entry="hook"), self.assertRaisesRegex(SystemExit, "ACP"):
            main("pre-commit")
        deleted = self.snapshot()
        with self.subTest(entry="commit"), self.assertRaisesRegex(SystemExit, "ACP"):
            check(deleted)
        with self.subTest(entry="range"), self.assertRaisesRegex(SystemExit, "ACP"):
            check_range(self.branch, six, deleted)
        check(old)

    def test_registration_range_accepts_only_isolated_acp(self):
        from guard import check_range
        self.stage(product())
        old = self.snapshot()
        self.stage(acp_product(), old)
        check_range(self.branch, old, self.snapshot())
        for extra in ('[dev-dependencies]\nrecords={path="../../core"}',
                      '[build-dependencies]\nexternal="1"'):
            bad = acp_product()
            bad[self.path] += extra
            self.stage(bad, old)
            with self.subTest(extra=extra), self.assertRaisesRegex(SystemExit, "ACP"):
                check_range(self.branch, old, self.snapshot())
        bad = acp_product()
        bad["Cargo.toml"] = bad["Cargo.toml"].replace('"adapters/acp"]', '"adapters/acp","unexpected"]')
        self.stage(bad, old)
        with self.assertRaisesRegex(SystemExit, "工作区成员"):
            check_range(self.branch, old, self.snapshot())
