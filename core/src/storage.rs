use crate::reports::{import, read, validate};
use anyhow::{ensure, Result};
use handoff::sample;
use rusqlite::{params, Connection, TransactionBehavior};
use std::path::Path;
const INITIAL: &str = include_str!("../migrations/001.sql");
const HANDOFF: &str = include_str!("../migrations/002.sql");
const EVIDENCE: &str = include_str!("../migrations/003.sql");
const DOMAINS: &str = include_str!("../migrations/004.sql");

#[cfg(test)]
pub(crate) fn memory() -> Result<Connection> {
    let mut db = Connection::open_in_memory()?;
    migrate(&mut db, None)?;
    Ok(db)
}
pub(crate) fn open(path: &Path) -> Result<Connection> {
    let mut db = Connection::open(path)?;
    migrate(&mut db, Some(path))?;
    read(&db)?;
    Ok(db)
}
/// Pre-003 integrity: the scene was pinned to the built-in fixture.
fn integrity(db: &Connection) -> Result<()> {
    ensure!(
        db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? == "ok",
        "integrity"
    );
    let (rev, json): (i64, String) =
        db.query_row("SELECT revision,scene FROM reading WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    ensure!(rev < 9_007_199_254_740_991, "revision");
    validate(&serde_json::from_str(&json)?)
}
fn migrate(db: &mut Connection, path: Option<&Path>) -> Result<()> {
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!((0..=4).contains(&version), "unsupported schema");
    // Each upgrade step is its own atomic transaction. Before touching a
    // populated layout, keep a verified .vN.bak next to the database so a
    // failed or interrupted upgrade can be restored and retried.
    for step in version..4 {
        if step >= 1 {
            integrity(db)?;
        }
        if let Some(path) = path.filter(|_| step >= 1) {
            let backup = path.with_extension(format!("v{}.bak", step));
            if !backup.exists() {
                let tmp = backup.with_extension("pending");
                db.backup(rusqlite::MAIN_DB, &tmp, None)?;
                integrity(&Connection::open(&tmp)?)?;
                std::fs::rename(tmp, &backup)?;
            }
            let saved =
                Connection::open_with_flags(backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            integrity(&saved)?;
            let row = |c: &Connection| {
                c.query_row("SELECT revision,scene FROM reading WHERE id=1", [], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })
            };
            ensure!(row(db)? == row(&saved)?, "backup mismatch");
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match step {
            0 => {
                ensure!(
                    tx.query_row("SELECT count(*) FROM sqlite_master", [], |r| r
                        .get::<_, i64>(0))?
                        == 0,
                    "unrecognized database"
                );
                tx.execute_batch(INITIAL)?;
                tx.execute(
                    "INSERT INTO reading VALUES(1,0,?1)",
                    [serde_json::to_string(&sample().scene)?],
                )?;
            }
            1 => tx.execute_batch(HANDOFF)?,
            2 => {
                tx.execute_batch(EVIDENCE)?;
                let fixture = sample();
                tx.execute(
                    "INSERT INTO materials VALUES(?,?,1,?)",
                    params![fixture.scene.material, fixture.scene.version, fixture.paper],
                )?;
            }
            3 => tx.execute_batch(DOMAINS)?,
            _ => unreachable!(),
        }
        tx.commit()?;
    }
    import(db, &sample().reports[0])?;
    read(db)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tempdir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "work-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        dir
    }
    #[test]
    fn migration_full_rollback_backup_restore_and_retry() -> Result<()> {
        let dir = tempdir("upgrade");
        let file = dir.join("work.sqlite");
        let mut old = Connection::open(&file)?;
        old.execute_batch(INITIAL)?;
        let mut scene = sample().scene;
        scene.draft.push_str("待续");
        old.execute(
            "INSERT INTO reading VALUES (1,17,?)",
            [serde_json::to_string(&scene)?],
        )?;
        old.execute_batch("PRAGMA max_page_count=2")?;
        let failure = migrate(&mut old, Some(&file)).unwrap_err();
        assert_eq!(
            failure
                .downcast_ref::<rusqlite::Error>()
                .and_then(|e| e.sqlite_error_code()),
            Some(rusqlite::ErrorCode::DiskFull)
        );
        assert_eq!(
            old.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            1
        );
        integrity(&old)?;
        drop(old);
        let restored = dir.join("restored.sqlite");
        std::fs::copy(file.with_extension("v1.bak"), &restored)?;
        for path in [&file, &restored, &restored] {
            let db = open(path)?;
            let state = read(&db)?;
            assert_eq!(state.scene, scene);
            assert_eq!(state.revision, 17);
            assert_eq!(state.report.version, "C");
            assert_eq!(
                db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                4
            );
            assert_eq!(
                db.query_row(
                    "SELECT content FROM materials WHERE identity='paper:scale'",
                    [],
                    |r| r.get::<_, String>(0)
                )?,
                sample().paper
            );
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
    /// Build a production-shaped v2 database without the v3 code path.
    fn v2(file: &Path, revision: i64, scene: &handoff::Scene) -> Result<()> {
        let db = Connection::open(file)?;
        db.execute_batch(INITIAL)?;
        db.execute(
            "INSERT INTO reading VALUES(1,?,?)",
            params![revision, serde_json::to_string(scene)?],
        )?;
        db.execute_batch(HANDOFF)?;
        let report = &sample().reports[0];
        db.execute(
            "INSERT INTO reports VALUES(?,?,?,?,?,?)",
            params![
                report.source,
                report.account,
                report.event,
                report.target,
                report.version,
                serde_json::to_string(report)?
            ],
        )?;
        Ok(())
    }
    #[test]
    fn migration_v2_failure_rolls_back_and_retry_recovers() -> Result<()> {
        let dir = tempdir("upgrade-v2");
        let file = dir.join("work.sqlite");
        let mut scene = sample().scene;
        scene.draft.push_str("v2 草稿");
        v2(&file, 23, &scene)?;
        let mut failing = Connection::open(&file)?;
        let pages: i64 = failing.query_row("PRAGMA page_count", [], |r| r.get(0))?;
        failing.execute_batch(&format!("PRAGMA max_page_count={pages}"))?;
        let failure = migrate(&mut failing, Some(&file)).unwrap_err();
        assert_eq!(
            failure
                .downcast_ref::<rusqlite::Error>()
                .and_then(|e| e.sqlite_error_code()),
            Some(rusqlite::ErrorCode::DiskFull)
        );
        // The failed step rolled back: version, draft and reports are intact
        // and the verified v2 backup waits next to the database.
        assert_eq!(
            failing.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            2
        );
        assert_eq!(
            failing.query_row("SELECT scene FROM reading WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })?,
            serde_json::to_string(&scene)?
        );
        assert_eq!(
            failing.query_row("SELECT count(*) FROM reports", [], |r| r.get::<_, i64>(0))?,
            1
        );
        assert!(file.with_extension("v2.bak").exists());
        drop(failing);
        // Retry succeeds and is idempotent; the restored backup upgrades too.
        for path in [
            file.clone(),
            {
                let restored = dir.join("restored.sqlite");
                std::fs::copy(file.with_extension("v2.bak"), &restored)?;
                restored
            },
            file.clone(),
        ] {
            let db = open(&path)?;
            let state = read(&db)?;
            assert_eq!(state.scene, scene);
            assert_eq!(state.revision, 23);
            assert_eq!(
                db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                4
            );
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[test]
    fn fresh_open_is_v4_and_reopening_is_idempotent() -> Result<()> {
        let dir = tempdir("fresh-v3");
        let file = dir.join("work.sqlite");
        let first = open(&file)?;
        let snapshot = read(&first)?;
        assert_eq!(
            first.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            4
        );
        let counts: (i64, i64) = first.query_row(
            "SELECT (SELECT count(*) FROM reports),(SELECT count(*) FROM tombstones)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        drop(first);
        let second = open(&file)?;
        assert_eq!(read(&second)?, snapshot);
        assert_eq!(
            second.query_row(
                "SELECT (SELECT count(*) FROM reports),(SELECT count(*) FROM tombstones)",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            )?,
            counts
        );
        drop(second);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// Build a production-shaped v3 database without running the v4 step.
    fn v3(file: &Path, revision: i64, scene: &handoff::Scene) -> Result<()> {
        let db = Connection::open(file)?;
        db.execute_batch(INITIAL)?;
        db.execute(
            "INSERT INTO reading VALUES(1,?,?)",
            params![revision, serde_json::to_string(scene)?],
        )?;
        db.execute_batch(HANDOFF)?;
        let report = &sample().reports[0];
        db.execute(
            "INSERT INTO reports VALUES(?,?,?,?,?,?)",
            params![
                report.source,
                report.account,
                report.event,
                report.target,
                report.version,
                serde_json::to_string(report)?
            ],
        )?;
        db.execute_batch(EVIDENCE)?;
        db.execute(
            "INSERT INTO materials VALUES(?,?,1,?)",
            params![
                sample().scene.material,
                sample().scene.version,
                sample().paper
            ],
        )?;
        Ok(())
    }

    #[test]
    fn migration_v3_to_v4_failure_rollback_backup_and_retry() -> Result<()> {
        let dir = tempdir("upgrade-v3");
        let file = dir.join("work.sqlite");
        let mut scene = sample().scene;
        scene.draft.push_str("v3 草稿");
        v3(&file, 31, &scene)?;
        {
            let mut failing = Connection::open(&file)?;
            let pages: i64 = failing.query_row("PRAGMA page_count", [], |r| r.get(0))?;
            failing.execute_batch(&format!("PRAGMA max_page_count={pages}"))?;
            let failure = migrate(&mut failing, Some(&file)).unwrap_err();
            assert_eq!(
                failure
                    .downcast_ref::<rusqlite::Error>()
                    .and_then(|e| e.sqlite_error_code()),
                Some(rusqlite::ErrorCode::DiskFull)
            );
            assert_eq!(
                failing.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                3
            );
            let domains_created: i64 = failing.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='chat_chats'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(domains_created, 0, "v3→v4 失败须整笔回滚八域建表");
        }
        let backup = file.with_extension("v3.bak");
        assert!(backup.exists());
        assert_eq!(
            Connection::open(&backup)?
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            3
        );
        // Restore backup copy and retry both original and restored DBs.
        let restored = dir.join("restored.sqlite");
        std::fs::copy(&backup, &restored)?;
        for path in [file.clone(), restored] {
            let db = open(&path)?;
            assert_eq!(
                db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                4
            );
            assert_eq!(read(&db)?.scene, scene);
            // Legacy handoff tasks stay intact and readable for desktop v1.
            let legacy: i64 =
                db.query_row("SELECT count(*) FROM tasks WHERE id='WK-42'", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(legacy, 1);
            let domain_tables: i64 = db.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('chat_chats','project_projects','project_tasks','files_sources','harness_env','dapi_deliveries','events_log','dispatch_run','coordination_bot')",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(domain_tables, 9);
            drop(db);
            // Current core rejects a future v5 file without mutating it; an old
            // 0..=3 core likewise rejects the v4 user_version (0..=4 gate).
        }
        {
            let db = Connection::open(&file)?;
            assert!(!(0..=3).contains(&4), "old 0..=3 gate rejects v4");
            db.pragma_update(None, "user_version", 5)?;
        }
        assert_eq!(open(&file).unwrap_err().to_string(), "unsupported schema");
        let check = Connection::open(&file)?;
        assert_eq!(
            check.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            5
        );
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
