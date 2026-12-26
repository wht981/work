use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug, PartialEq)]
pub struct GrantRow {
    pub id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub expires_at: String,
    /// `expires_at` parsed to UTC epoch milliseconds; all gating uses this
    /// integer, never the display text.
    pub expires_at_ms: i64,
    pub revoked: bool,
    pub revision: i64,
}

fn grant_row(row: &rusqlite::Row) -> rusqlite::Result<GrantRow> {
    Ok(GrantRow {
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

const GRANT_COLS: &str =
    "id,source_id,account_id,profile_id,expires_at,expires_at_ms,revoked,revision";

/// A live grant covering one (source, account, profile) key at `now_ms`.
pub fn grant_for(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    now_ms: i64,
) -> Result<Option<GrantRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {GRANT_COLS} FROM harness_read_grant WHERE source_id=? AND account_id=? AND profile_id=? AND revoked=0 AND expires_at_ms>? ORDER BY expires_at_ms DESC LIMIT 1"),
            params![source, account, profile, now_ms],
            grant_row,
        )
        .optional()?)
}

/// The newest grant for one key regardless of state, used to tell an
/// expired or withdrawn grant apart from one that never existed.
pub fn grant_latest(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
) -> Result<Option<GrantRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {GRANT_COLS} FROM harness_read_grant WHERE source_id=? AND account_id=? AND profile_id=? ORDER BY expires_at_ms DESC, rowid DESC LIMIT 1"),
            params![source, account, profile],
            grant_row,
        )
        .optional()?)
}

/// Effective grant for external checks: a live unrevoked/unexpired grant wins
/// over any revoked or expired row; only when no live grant exists do we fall
/// back to the latest grant to distinguish withdrawn from expired.
pub fn grant_effective(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    now_ms: i64,
) -> Result<Option<GrantRow>> {
    if let Some(live) = grant_for(db, source, account, profile, now_ms)? {
        return Ok(Some(live));
    }
    grant_latest(db, source, account, profile)
}

/// The earliest expiry among live grants for one key: the conservative
/// permission deadline for new subscriptions, as display text plus its
/// parsed integer instant.
pub fn grant_min_expiry(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    now_ms: i64,
) -> Result<Option<(String, i64)>> {
    Ok(db
        .query_row(
            "SELECT expires_at,expires_at_ms FROM harness_read_grant WHERE source_id=? AND account_id=? AND profile_id=? AND revoked=0 AND expires_at_ms>? ORDER BY expires_at_ms ASC LIMIT 1",
            params![source, account, profile, now_ms],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn grant_insert(db: &Connection, row: &GrantRow) -> Result<()> {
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
            row.revision
        ],
    )?;
    if crate::ledger::table_exists(db, "dispatch_read_grant") {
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
                row.revision
            ],
        )?;
    }
    Ok(())
}

pub fn grant_revoke(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "UPDATE harness_read_grant SET revoked=1, revision=revision+1 WHERE id=? AND revoked=0",
        [id],
    )?;
    if crate::ledger::table_exists(db, "dispatch_read_grant") {
        db.execute(
            "UPDATE dispatch_read_grant SET revoked=1, revision=revision+1 WHERE id=? AND revoked=0",
            [id],
        )?;
    }
    Ok(())
}

pub fn grant_revoke_subject(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
) -> Result<usize> {
    let changed = db.execute(
        "UPDATE harness_read_grant SET revoked=1, revision=revision+1 WHERE source_id=? AND account_id=? AND profile_id=? AND revoked=0",
        params![source, account, profile],
    )?;
    if crate::ledger::table_exists(db, "dispatch_read_grant") {
        db.execute(
            "UPDATE dispatch_read_grant SET revoked=1, revision=revision+1 WHERE source_id=? AND account_id=? AND profile_id=? AND revoked=0",
            params![source, account, profile],
        )?;
    }
    Ok(changed)
}
