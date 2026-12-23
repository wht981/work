use crate::reports::{import, read, validate};
use anyhow::{ensure, Result};
use handoff::sample;
use rusqlite::{Connection, TransactionBehavior};
use std::path::Path;
const INITIAL: &str = include_str!("../migrations/001.sql");
const HANDOFF: &str = include_str!("../migrations/002.sql");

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
    ensure!((0..=2).contains(&version), "unsupported schema");
    if version == 2 {
        return Ok(());
    }
    if version == 1 {
        integrity(db)?;
        let backup = path.unwrap().with_extension("v1.bak");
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
    if version == 0 {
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
    tx.execute_batch(HANDOFF)?;
    import(&tx, &sample().reports[0])?;
    read(&tx)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration_full_rollback_backup_restore_and_retry() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "work-upgrade-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        std::fs::create_dir(&dir)?;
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
                2
            );
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
