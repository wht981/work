use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug, PartialEq)]
pub struct ReadGrantRow {
    pub id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub expires_at: String,
    pub expires_at_ms: i64,
    pub revoked: bool,
    pub revision: i64,
}

const READ_GRANT_COLS: &str =
    "id,source_id,account_id,profile_id,expires_at,expires_at_ms,revoked,revision";

fn read_grant_row(row: &rusqlite::Row) -> rusqlite::Result<ReadGrantRow> {
    Ok(ReadGrantRow {
        id: row.get(0)?,
        source_id: row.get(1)?,
        account_id: row.get(2)?,
        profile_id: row.get(3)?,
        expires_at: row.get(4)?,
        expires_at_ms: row.get(5)?,
        revoked: row.get(6)?,
        revision: row.get(7)?,
    })
}

pub fn read_grant_latest(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
) -> Result<Option<ReadGrantRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {READ_GRANT_COLS} FROM dispatch_read_grant WHERE source_id=? AND account_id=? AND profile_id=? ORDER BY expires_at_ms DESC, rowid DESC LIMIT 1"
            ),
            params![source, account, profile],
            read_grant_row,
        )
        .optional()?)
}

/// Effective external read grant: prefer a live unrevoked/unexpired row so a
/// revoked or expired long-TTL row cannot shadow a valid shorter-TTL grant;
/// fall back to latest row only when no live grant exists.
pub fn read_grant_effective(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    now_ms: i64,
) -> Result<Option<ReadGrantRow>> {
    let live: Option<ReadGrantRow> = db
        .query_row(
            &format!(
                "SELECT {READ_GRANT_COLS} FROM dispatch_read_grant WHERE source_id=? AND account_id=? AND profile_id=? AND revoked=0 AND expires_at_ms>? ORDER BY expires_at_ms DESC, rowid DESC LIMIT 1"
            ),
            params![source, account, profile, now_ms],
            read_grant_row,
        )
        .optional()?;
    if live.is_some() {
        return Ok(live);
    }
    read_grant_latest(db, source, account, profile)
}

pub fn read_grant(db: &Connection, id: &str) -> Result<Option<ReadGrantRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {READ_GRANT_COLS} FROM dispatch_read_grant WHERE id=?"),
            [id],
            read_grant_row,
        )
        .optional()?)
}

pub fn read_grant_insert(db: &Connection, row: &ReadGrantRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_read_grant VALUES(?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.source_id,
            row.account_id,
            row.profile_id,
            row.expires_at,
            row.expires_at_ms,
            row.revoked,
            row.revision,
        ],
    )?;
    if crate::ledger::table_exists(db, "harness_read_grant") {
        db.execute(
            "INSERT INTO harness_read_grant VALUES(?,?,?,?,?,?,?,?)",
            params![
                row.id,
                row.source_id,
                row.account_id,
                row.profile_id,
                row.expires_at,
                row.expires_at_ms,
                row.revoked,
                row.revision,
            ],
        )?;
    }
    Ok(())
}

pub fn read_grant_revoke(db: &Connection, id: &str) -> Result<bool> {
    let changed = db.execute(
        "UPDATE dispatch_read_grant SET revoked=1, revision=revision+1 WHERE id=? AND revoked=0",
        [id],
    )?;
    if crate::ledger::table_exists(db, "harness_read_grant") {
        db.execute(
            "UPDATE harness_read_grant SET revoked=1, revision=revision+1 WHERE id=? AND revoked=0",
            [id],
        )?;
    }
    Ok(changed == 1)
}

pub fn read_grant_revoke_subject(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
) -> Result<usize> {
    let changed = db.execute(
        "UPDATE dispatch_read_grant SET revoked=1, revision=revision+1 WHERE source_id=? AND account_id=? AND profile_id=? AND revoked=0",
        params![source, account, profile],
    )?;
    if crate::ledger::table_exists(db, "harness_read_grant") {
        db.execute(
            "UPDATE harness_read_grant SET revoked=1, revision=revision+1 WHERE source_id=? AND account_id=? AND profile_id=? AND revoked=0",
            params![source, account, profile],
        )?;
    }
    Ok(changed)
}

pub fn generation(db: &Connection, route_ref: &str) -> Result<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT generation FROM dispatch_generation WHERE route_ref=?",
            [route_ref],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn generation_set(db: &Connection, route_ref: &str, generation: i64) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_generation VALUES(?,?) ON CONFLICT(route_ref) DO UPDATE SET generation=excluded.generation",
        params![route_ref, generation],
    )?;
    Ok(())
}

pub fn generation_advance(db: &Connection, route_ref: &str) -> Result<i64> {
    let current = generation(db, route_ref)?.unwrap_or(0);
    let next = current
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("路由代次已用尽。"))?;
    generation_set(db, route_ref, next)?;
    Ok(next)
}

/// Current target version: first the dispatch target seam (#74 wires real
/// sources), then the existing #13 task registry as a fallback.
pub fn target_version(db: &Connection, target_id: &str) -> Result<Option<String>> {
    let direct: Option<String> = db
        .query_row(
            "SELECT current_version FROM dispatch_target WHERE target_id=?",
            [target_id],
            |r| r.get(0),
        )
        .optional()?;
    if direct.is_some() {
        return Ok(direct);
    }
    if crate::ledger::table_exists(db, "tasks") {
        return Ok(db
            .query_row(
                "SELECT current_version FROM tasks WHERE id=?",
                [target_id],
                |r| r.get(0),
            )
            .optional()?);
    }
    Ok(None)
}

pub fn target_set(db: &Connection, target_id: &str, version: &str) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_target VALUES(?,?) ON CONFLICT(target_id) DO UPDATE SET current_version=excluded.current_version",
        params![target_id, version],
    )?;
    if crate::ledger::table_exists(db, "tasks") {
        db.execute(
            "UPDATE tasks SET current_version=?2 WHERE id=?1",
            params![target_id, version],
        )?;
    }
    Ok(())
}
