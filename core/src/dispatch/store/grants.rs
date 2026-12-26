use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug, PartialEq)]
pub struct ScopeRow {
    pub id: String,
    pub revision: i64,
    pub actor_id: String,
    pub origin_id: String,
    pub action: String,
    pub account_id: String,
    pub profile_id: String,
    pub target_id: String,
    pub target_version: String,
    pub content_ref: String,
    pub route_ref: String,
    pub capability_revision: i64,
    pub limits_ref: String,
    pub expires_at: String,
    pub expires_at_ms: i64,
    pub source_id: String,
    pub generation: i64,
    pub approval_state: String,
}

const SCOPE_COLS: &str = "id,revision,actor_id,origin_id,action,account_id,profile_id,target_id,target_version,content_ref,route_ref,capability_revision,limits_ref,expires_at,expires_at_ms,source_id,generation,approval_state";

fn scope_row(row: &rusqlite::Row) -> rusqlite::Result<ScopeRow> {
    Ok(ScopeRow {
        id: row.get(0)?,
        revision: row.get(1)?,
        actor_id: row.get(2)?,
        origin_id: row.get(3)?,
        action: row.get(4)?,
        account_id: row.get(5)?,
        profile_id: row.get(6)?,
        target_id: row.get(7)?,
        target_version: row.get(8)?,
        content_ref: row.get(9)?,
        route_ref: row.get(10)?,
        capability_revision: row.get(11)?,
        limits_ref: row.get(12)?,
        expires_at: row.get(13)?,
        expires_at_ms: row.get(14)?,
        source_id: row.get(15)?,
        generation: row.get(16)?,
        approval_state: row.get(17)?,
    })
}

pub fn scope(db: &Connection, id: &str) -> Result<Option<ScopeRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {SCOPE_COLS} FROM dispatch_scope WHERE id=?"),
            [id],
            scope_row,
        )
        .optional()?)
}

pub fn scope_insert(db: &Connection, row: &ScopeRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_scope VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.revision,
            row.actor_id,
            row.origin_id,
            row.action,
            row.account_id,
            row.profile_id,
            row.target_id,
            row.target_version,
            row.content_ref,
            row.route_ref,
            row.capability_revision,
            row.limits_ref,
            row.expires_at,
            row.expires_at_ms,
            row.source_id,
            row.generation,
            row.approval_state,
        ],
    )?;
    Ok(())
}

pub fn scope_set_approval_state(db: &Connection, id: &str, state: &str) -> Result<()> {
    db.execute(
        "UPDATE dispatch_scope SET approval_state=? WHERE id=?",
        params![state, id],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct GrantRow {
    pub id: String,
    pub revision: i64,
    pub scope_id: String,
    pub scope_revision: i64,
    pub authority_id: String,
    pub permission: String,
    pub expires_at: String,
    pub expires_at_ms: i64,
    pub revoked: bool,
    pub spent_by: Option<String>,
}

const GRANT_COLS: &str =
    "id,revision,scope_id,scope_revision,authority_id,permission,expires_at,expires_at_ms,revoked,spent_by";

fn grant_row(row: &rusqlite::Row) -> rusqlite::Result<GrantRow> {
    Ok(GrantRow {
        id: row.get(0)?,
        revision: row.get(1)?,
        scope_id: row.get(2)?,
        scope_revision: row.get(3)?,
        authority_id: row.get(4)?,
        permission: row.get(5)?,
        expires_at: row.get(6)?,
        expires_at_ms: row.get(7)?,
        revoked: row.get(8)?,
        spent_by: row.get(9)?,
    })
}

pub fn grant(db: &Connection, id: &str) -> Result<Option<GrantRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {GRANT_COLS} FROM dispatch_grant WHERE id=?"),
            [id],
            grant_row,
        )
        .optional()?)
}

pub fn grant_for_scope(
    db: &Connection,
    scope_id: &str,
    scope_revision: i64,
) -> Result<Option<GrantRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {GRANT_COLS} FROM dispatch_grant WHERE scope_id=? AND scope_revision=? ORDER BY rowid DESC LIMIT 1"
            ),
            params![scope_id, scope_revision],
            grant_row,
        )
        .optional()?)
}

pub fn grants_for_scope(db: &Connection, scope_id: &str) -> Result<Vec<GrantRow>> {
    let mut stmt = db.prepare(&format!(
        "SELECT {GRANT_COLS} FROM dispatch_grant WHERE scope_id=? ORDER BY rowid"
    ))?;
    let rows = stmt.query_map([scope_id], grant_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// The latest disclosure grant bound to one reviewed result and version,
/// restricted to the same trusted subject (source/account/profile/actor) as
/// the waiting run. A grant issued by another profile or principal never
/// authorizes disclosure into this run's channel.
pub fn disclose_grant(
    db: &Connection,
    source_id: &str,
    account_id: &str,
    profile_id: &str,
    actor_id: &str,
    review_run_id: &str,
    version: &str,
) -> Result<Option<GrantRow>> {
    Ok(db
        .query_row(
            "SELECT g.id,g.revision,g.scope_id,g.scope_revision,g.authority_id,g.permission,g.expires_at,g.expires_at_ms,g.revoked,g.spent_by FROM dispatch_grant g JOIN dispatch_scope s ON s.id=g.scope_id AND s.revision=g.scope_revision WHERE g.permission='disclose' AND s.target_id=? AND s.target_version=? AND s.source_id=? AND s.account_id=? AND s.profile_id=? AND s.actor_id=? AND g.authority_id=? ORDER BY g.rowid DESC LIMIT 1",
            params![
                review_run_id,
                version,
                source_id,
                account_id,
                profile_id,
                actor_id,
                actor_id
            ],
            grant_row,
        )
        .optional()?)
}

pub fn grant_insert(db: &Connection, row: &GrantRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_grant VALUES(?,?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.revision,
            row.scope_id,
            row.scope_revision,
            row.authority_id,
            row.permission,
            row.expires_at,
            row.expires_at_ms,
            row.revoked,
            row.spent_by,
        ],
    )?;
    Ok(())
}

/// Spend one grant atomically: success is exactly one conditional update.
pub fn grant_spend(db: &Connection, id: &str, revision: i64, run_id: &str) -> Result<bool> {
    Ok(db.execute(
        "UPDATE dispatch_grant SET spent_by=?, revision=revision+1 WHERE id=? AND revision=? AND spent_by IS NULL AND revoked=0",
        params![run_id, id, revision],
    )? == 1)
}

pub fn grant_revoke(db: &Connection, id: &str, revision: i64) -> Result<Option<i64>> {
    let changed = db.execute(
        "UPDATE dispatch_grant SET revoked=1, revision=revision+1 WHERE id=? AND revision=? AND revoked=0",
        params![id, revision],
    )?;
    if changed != 1 {
        return Ok(None);
    }
    let new_revision: i64 = db.query_row(
        "SELECT revision FROM dispatch_grant WHERE id=?",
        [id],
        |r| r.get(0),
    )?;
    Ok(Some(new_revision))
}

pub fn scope_limit(db: &Connection, scope_id: &str) -> Result<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT remaining FROM dispatch_scope_limit WHERE scope_id=?",
            [scope_id],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn scope_limit_set(db: &Connection, scope_id: &str, remaining: i64) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_scope_limit VALUES(?,?) ON CONFLICT(scope_id) DO UPDATE SET remaining=excluded.remaining",
        params![scope_id, remaining],
    )?;
    Ok(())
}

pub fn scope_limit_decrement(db: &Connection, scope_id: &str, amount: i64) -> Result<bool> {
    Ok(db.execute(
        "UPDATE dispatch_scope_limit SET remaining=remaining-? WHERE scope_id=? AND remaining>=?",
        params![amount, scope_id, amount],
    )? == 1)
}
