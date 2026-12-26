use super::exp_iso;
use super::now_s;
use super::open_core;
use super::temp_db_path;
use crate::chat;
use crate::chat::GrantKey;
use crate::chat::MaterialState;
use crate::dispatch::DispatchCaller;
use handoff::api::execution::ReadRun;
use rusqlite::Connection;
use rusqlite::Transaction;

// ===========================================================================
// 1. Migration, schema parity and legacy table non-collision.
// ===========================================================================

#[test]
fn migration_v4_fresh_vs_v3_upgrade_schema_and_legacy_intact() {
    assert_eq!(chat::iso8601(now_s()), "2026-12-25T00:00:00Z");
    let dir_a = temp_db_path("fresh");
    let dir_b = temp_db_path("upv3");
    {
        let a = crate::Core::open(&dir_a).unwrap();
        let v: i64 =
            a.db.query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
        assert_eq!(v, 4);
    }
    // Build v3 DB manually from 001..003 SQL without touching 004.
    {
        let db = Connection::open(&dir_b).unwrap();
        db.execute_batch(include_str!("../../../migrations/001.sql"))
            .unwrap();
        let sample = handoff::sample();
        db.execute(
            "INSERT INTO reading VALUES(1,7,?1)",
            [serde_json::to_string(&sample.scene).unwrap()],
        )
        .unwrap();
        db.execute_batch(include_str!("../../../migrations/002.sql"))
            .unwrap();
        db.execute_batch(include_str!("../../../migrations/003.sql"))
            .unwrap();
        db.execute(
            "INSERT INTO materials VALUES(?,?,1,?)",
            rusqlite::params![sample.scene.material, sample.scene.version, sample.paper],
        )
        .unwrap();
        let v: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, 3);
    }
    let b = crate::Core::open(&dir_b).unwrap();
    let a = crate::Core::open(&dir_a).unwrap();
    for db in [&a.db, &b.db] {
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            4
        );
        assert_eq!(
            db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }
    // Legacy tables keep exact 002.sql shape and seed rows.
    let old_cols: i64 =
        a.db.query_row(
            "SELECT count(*) FROM pragma_table_info('projects')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(old_cols, 2);
    let new_proj_cols: i64 =
        a.db.query_row(
            "SELECT count(*) FROM pragma_table_info('project_projects')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(new_proj_cols, 5);
    let legacy_wk: String =
        b.db.query_row(
            "SELECT current_version FROM tasks WHERE id='WK-42'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(legacy_wk, "C");

    // Compare every table's column names & order between fresh v4 and upgraded v4.
    let tables: Vec<String> = {
        let mut stmt = a
            .db
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert!(
        tables.len() >= 130,
        "expected all domain tables, got {}",
        tables.len()
    );
    for t in &tables {
        let cols_of = |db: &Connection, name: &str| -> Vec<String> {
            let mut s = db.prepare(&format!("PRAGMA table_info('{name}')")).unwrap();
            s.query_map([], |r| r.get::<_, String>(1))
                .unwrap()
                .map(|x| x.unwrap())
                .collect()
        };
        let ca = cols_of(&a.db, t);
        let cb = cols_of(&b.db, t);
        assert_eq!(ca, cb, "column order mismatch on {t}");
    }
    let fk_violations: i64 =
        a.db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_violations, 0);

    // Module-level lazy init is compatible with 004 tables (IF NOT EXISTS).
    crate::project::init(&b.db).unwrap();
    crate::materials::init(&b.db).unwrap();
    crate::events::init(&b.db).unwrap();
    crate::coordination::init(&b.db).unwrap();
    let _ = crate::Core::open(&dir_b).unwrap(); // reopen idempotent
    let _ = std::fs::remove_file(&dir_a);
    let _ = std::fs::remove_file(&dir_b);
    let _ = std::fs::remove_file(dir_a.with_extension("v1.bak"));
    let _ = std::fs::remove_file(dir_a.with_extension("v2.bak"));
    let _ = std::fs::remove_file(dir_b.with_extension("v3.bak"));
    for p in [&dir_a, &dir_b] {
        for ext in ["v1.bak", "v2.bak", "v3.bak"] {
            let _ = std::fs::remove_file(p.with_extension(ext));
        }
    }
}

#[test]
fn module_lazy_init_column_order_matches_004() {
    let bare = Connection::open_in_memory().unwrap();
    crate::chat::Chat::new(&bare, DummyCH, DummyCE).unwrap();
    crate::project::init(&bare).unwrap();
    crate::materials::init(&bare).unwrap();
    crate::events::init(&bare).unwrap();
    crate::coordination::init(&bare).unwrap();
    let mut bare_mut = Connection::open_in_memory().unwrap();
    crate::delivery::DeliveryApi::init(&mut bare_mut).unwrap();

    let full = open_core();
    let mut lazy_core = crate::Core {
        db: Connection::open_in_memory().unwrap(),
        pool: (),
        wire: (),
    };
    let dc = DispatchCaller::new("srcA", "user-1", "acctA", "profA", &["read"]);
    let _ = lazy_core.execution_read_run(
        &dc,
        &ReadRun {
            request_id: None,
            run_id: Some("r-none".into()),
            message_id: None,
        },
    );
    lazy_core
        .harness_register_read_grant(&crate::harness::ReadGrantInput {
            id: "h-rg-lazy".into(),
            source_id: "srcA".into(),
            account_id: "acctA".into(),
            profile_id: "profA".into(),
            expires_at: exp_iso(),
        })
        .unwrap();

    for table in [
        "chat_chats",
        "chat_attempts",
        "project_projects",
        "project_tasks",
        "files_sources",
        "files_lookups",
        "files_repository_sources",
        "dapi_deliveries",
        "events_log",
        "dispatch_receipt",
        "dispatch_run",
        "dispatch_budget_pool",
        "harness_env",
        "harness_route",
        "harness_read_grant",
        "coordination_participation",
        "coordination_page_cursor",
    ] {
        let cols_of = |db: &Connection, name: &str| -> Vec<(String, String, Option<String>)> {
            let mut s = db.prepare(&format!("PRAGMA table_info('{name}')")).unwrap();
            s.query_map([], |r| {
                Ok((
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .unwrap()
            .map(|x| x.unwrap())
            .collect()
        };
        let src_db: &Connection = if table.starts_with("dapi_") {
            &bare_mut
        } else if table.starts_with("dispatch_") || table.starts_with("harness_") {
            &lazy_core.db
        } else {
            &bare
        };
        assert_eq!(
            cols_of(src_db, table),
            cols_of(&full.db, table),
            "004 column order differs from module DDL for {table}"
        );
    }
}

struct DummyCH;
impl crate::chat::ChatHarnessPort for DummyCH {
    fn route(&self, _: &str) -> Option<crate::chat::RouteSnapshot> {
        None
    }
    fn grant(&self, _: &GrantKey) -> Option<crate::chat::GrantState> {
        None
    }
    fn spend_grant(&self, _: &Transaction<'_>, _: &GrantKey) -> bool {
        false
    }
    fn now(&self) -> i64 {
        0
    }
    fn online(&self) -> bool {
        false
    }
    fn read_live(&self, _: &GrantKey) -> bool {
        false
    }
    fn material(&self, _: &str) -> Option<crate::chat::MaterialInfo> {
        None
    }
    fn material_version(&self, _: &str, _: &str) -> crate::chat::MaterialState {
        MaterialState::Missing
    }
}
struct DummyCE;
impl crate::chat::ChatExecutionPort for DummyCE {
    fn submit(&mut self, _: &crate::chat::FrozenSend) -> crate::chat::DispatchResult {
        crate::chat::DispatchResult::NotSent
    }
    fn reconcile(
        &mut self,
        _: &crate::chat::FrozenSend,
        _: &str,
    ) -> Option<crate::chat::IncomingReceipt> {
        None
    }
}
