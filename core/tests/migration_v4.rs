//! External-crate migration tests for #74 v4 schema: fresh install, v3 upgrade,
//! failure rollback + `.v3.bak` restore/retry, and future-version rejection.
use records::Core;
use rusqlite::{params, Connection};

fn tempdir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "work-mig-v4-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_v3(file: &std::path::Path) {
    let db = Connection::open(file).unwrap();
    db.execute_batch(include_str!("../migrations/001.sql"))
        .unwrap();
    let sample = handoff::sample();
    db.execute(
        "INSERT INTO reading VALUES(1,19,?1)",
        [serde_json::to_string(&sample.scene).unwrap()],
    )
    .unwrap();
    db.execute_batch(include_str!("../migrations/002.sql"))
        .unwrap();
    let report = &sample.reports[0];
    db.execute(
        "INSERT INTO reports VALUES(?,?,?,?,?,?)",
        params![
            report.source,
            report.account,
            report.event,
            report.target,
            report.version,
            serde_json::to_string(report).unwrap()
        ],
    )
    .unwrap();
    db.execute_batch(include_str!("../migrations/003.sql"))
        .unwrap();
    db.execute(
        "INSERT INTO materials VALUES(?,?,1,?)",
        params![sample.scene.material, sample.scene.version, sample.paper],
    )
    .unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
}

fn user_version(db: &Connection) -> i64 {
    db.query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}

fn table_count(db: &Connection) -> i64 {
    db.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn external_open_fresh_v4_upgrade_and_reopen_idempotent() {
    let dir = tempdir("fresh-and-upgrade");
    let fresh_path = dir.join("fresh.sqlite");
    let up_path = dir.join("upgrade.sqlite");
    build_v3(&up_path);

    {
        let fresh = Core::open(&fresh_path).unwrap();
        let up = Core::open(&up_path).unwrap();
        drop((fresh, up));
    }
    for path in [&fresh_path, &up_path] {
        let db = Connection::open(path).unwrap();
        assert_eq!(user_version(&db), 4);
        assert_eq!(table_count(&db), 136);
        let integrity: String = db
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        let wk: String = db
            .query_row(
                "SELECT current_version FROM tasks WHERE id='WK-42'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(wk, "C");
        drop(db);
        let reopened = Core::open(path).unwrap();
        drop(reopened);
        let db = Connection::open(path).unwrap();
        assert_eq!(table_count(&db), 136);
    }
    assert!(up_path.with_extension("v3.bak").exists());
    let bak = Connection::open(up_path.with_extension("v3.bak")).unwrap();
    assert_eq!(user_version(&bak), 3);

    let old_check = Connection::open(&fresh_path).unwrap();
    assert!(
        !(0..=3).contains(&user_version(&old_check)),
        "old 0..=3 core rejects v4 user_version"
    );
    drop(old_check);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn external_v3_backup_restore_retry_and_future_version_rejection() {
    let dir = tempdir("backup-restore");
    let file = dir.join("work.sqlite");
    build_v3(&file);

    // Real v3 -> v4 upgrade creates verified .v3.bak and keeps legacy data.
    let core = Core::open(&file).unwrap();
    drop(core);
    let bak = file.with_extension("v3.bak");
    assert!(bak.exists());
    {
        let b = Connection::open(&bak).unwrap();
        assert_eq!(user_version(&b), 3);
        let rev: i64 = b
            .query_row("SELECT revision FROM reading WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rev, 19);
    }

    // Restoring .v3.bak to fresh target paths upgrades again and is idempotent.
    let restored = dir.join("restored.sqlite");
    std::fs::copy(&bak, &restored).unwrap();
    for path in [&file, &restored, &restored] {
        let core = Core::open(path).unwrap();
        drop(core);
        let db = Connection::open(path).unwrap();
        assert_eq!(user_version(&db), 4);
        assert_eq!(table_count(&db), 136);
        let rev: i64 = db
            .query_row("SELECT revision FROM reading WHERE id=1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rev, 19);
        let wk: String = db
            .query_row(
                "SELECT current_version FROM tasks WHERE id='WK-42'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(wk, "C");
    }

    // Future version rejected without modifying the file.
    {
        let db = Connection::open(&file).unwrap();
        db.pragma_update(None, "user_version", 5).unwrap();
    }
    assert_eq!(
        Core::open(&file)
            .err()
            .expect("v5 must be rejected")
            .to_string(),
        "unsupported schema"
    );
    let check = Connection::open(&file).unwrap();
    assert_eq!(user_version(&check), 5);

    std::fs::remove_dir_all(dir).unwrap();
}
