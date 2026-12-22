//! The desktop owns the only writable connection. Never expose SQL through IPC.
use anyhow::{ensure, Result};
use handoff::*;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::path::Path;

const INITIAL: &str = include_str!("../migrations/001.sql");
const HANDOFF: &str = include_str!("../migrations/002.sql");

pub fn memory() -> Result<Connection> {
    let mut db = Connection::open_in_memory()?;
    migrate(&mut db, None)?;
    Ok(db)
}
pub fn open(path: &Path) -> Result<Connection> {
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

#[derive(Debug, PartialEq)]
pub enum Imported {
    New,
    Duplicate,
    Conflict,
}
pub fn import(db: &Connection, report: &Report) -> Result<Imported> {
    ensure!(
        report.attempt.is_none()
            && [
                &report.source,
                &report.account,
                &report.event,
                &report.version,
                &report.time,
                &report.evidence
            ]
            .iter()
            .all(|s| !s.trim().is_empty()),
        "unverified"
    );
    let json = serde_json::to_string(report)?;
    let key = params![report.source, report.account, report.event];
    let old: Option<String> = db
        .query_row(
            "SELECT payload FROM reports WHERE source=? AND account=? AND event=?",
            key,
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = old {
        return Ok(if old == json {
            Imported::Duplicate
        } else {
            Imported::Conflict
        });
    }
    db.execute(
        "INSERT INTO reports VALUES(?,?,?,?,?,?)",
        params![
            report.source,
            report.account,
            report.event,
            report.target,
            report.version,
            json
        ],
    )?;
    Ok(Imported::New)
}
fn validate(scene: &Scene) -> Result<()> {
    let fixture = sample();
    ensure!(
        scene.material == fixture.scene.material && scene.version == fixture.scene.version,
        "material"
    );
    ensure!(
        matches!(scene.focus.as_str(), "paper" | "draft")
            && scene.draft.encode_utf16().count() <= 8192
            && !scene.draft.contains('\r'),
        "invalid"
    );
    for (a, text) in [(&scene.paper, &fixture.paper), (&scene.note, &scene.draft)] {
        let units: Vec<_> = text.encode_utf16().collect();
        ensure!(
            a.start <= a.end
                && a.end as usize <= units.len()
                && a.scroll <= 1_000_000
                && matches!(a.direction.as_str(), "none" | "backward" | "forward"),
            "anchor"
        );
        for i in [a.start, a.end] {
            ensure!(
                !matches!(units.get(i as usize), Some(0xdc00..=0xdfff)),
                "surrogate"
            )
        }
    }
    Ok(())
}
pub fn read(db: &Connection) -> Result<Snapshot> {
    let (revision, json): (i64, String) =
        db.query_row("SELECT revision,scene FROM reading WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let scene = serde_json::from_str(&json)?;
    validate(&scene)?;
    // Version drift makes a delivery historical. It must not invalidate the
    // independent reading scene, nor turn old evidence into a new report.
    let (payload, target, version, event, current_version): (String, String, String, String, String) = db.query_row(
        "SELECT payload, target, version, reports.event, current_version FROM reports JOIN tasks ON target=tasks.id
         JOIN selection ON reports.event=selection.event
         WHERE source='manual' AND account='sample' AND selection.id=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    let report: Report = serde_json::from_str(&payload)?;
    ensure!(
        sample().reports[..2].contains(&report)
            && report.target == target
            && report.version == version
            && report.event == event,
        "unverified"
    );
    let last: Option<String> = if report.version == current_version {
        db.query_row(
            "SELECT payload FROM decisions WHERE target=? AND version=? AND event=?
         ORDER BY revision DESC LIMIT 1",
            params![report.target, report.version, report.event],
            |r| r.get(0),
        )
        .optional()?
    } else {
        None
    };
    Ok(Snapshot {
        revision,
        scene,
        report,
        current_version,
        // A resume remains in the audit log, but clears the effective decision.
        // Older readers only know defer and return.
        decision: last
            .map(|s| serde_json::from_str::<Decision>(&s))
            .transpose()?
            .filter(|d| d.action != "resume"),
    })
}
/// Accept only a stable reference from the local catalog. The renderer supplies no evidence.
pub fn select(db: &mut Connection, expected: i64, event: &str) -> Result<Snapshot> {
    let fixture = sample();
    let report = fixture.reports[..2]
        .iter()
        .find(|r| r.event == event)
        .ok_or_else(|| anyhow::anyhow!("unavailable"))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        tx.execute(
            "UPDATE reading SET revision=revision+1 WHERE id=1 AND revision=?",
            [expected]
        )? == 1,
        "conflict"
    );
    ensure!(
        import(&tx, report)? != Imported::Conflict,
        "conflicting report"
    );
    tx.execute("UPDATE selection SET event=? WHERE id=1", [event])?;
    let next = read(&tx)?;
    ensure!(
        next.report == *report && next.current_version == report.version,
        "stale report"
    );
    tx.commit()?;
    Ok(next)
}

pub fn save(
    db: &mut Connection,
    expected: i64,
    scene: &Scene,
    decision: Option<&Decision>,
) -> Result<i64> {
    validate(scene)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        expected >= 0
            && expected < 9_007_199_254_740_990
            && tx.execute(
                "UPDATE reading SET revision=revision+1,scene=? WHERE id=1 AND revision=?",
                params![serde_json::to_string(scene)?, expected]
            )? == 1,
        "conflict"
    );
    if let Some(d) = decision {
        let current = read(&tx)?;
        let r = current.report;
        ensure!(r.version == current.current_version, "stale report");
        ensure!(
            (&d.target, &d.version, &d.event) == (&r.target, &r.version, &r.event),
            "stale"
        );
        ensure!(
            (matches!(d.action.as_str(), "defer" | "return")
                || (d.action == "resume"
                    && d.reason.is_empty()
                    && current.decision.is_some_and(|last| last.action == "defer")))
                && d.reason.encode_utf16().count() <= 500,
            "decision"
        );
        tx.execute(
            "INSERT INTO decisions VALUES(?,'local',?,?,?,?)",
            params![
                expected + 1,
                d.target,
                d.version,
                d.event,
                serde_json::to_string(d)?
            ],
        )?;
    }
    tx.commit()?;
    Ok(expected + 1)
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
