use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug, PartialEq)]
pub struct EnvRow {
    pub id: String,
    pub revision: i64,
    pub display_name: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub client_version: String,
    pub protocol_version: String,
    pub generation: i64,
}

const ENV_COLS: &str =
    "id,revision,display_name,source_id,account_id,profile_id,client_version,protocol_version,generation";

fn env_row(row: &rusqlite::Row) -> rusqlite::Result<EnvRow> {
    Ok(EnvRow {
        id: row.get(0)?,
        revision: row.get(1)?,
        display_name: row.get(2)?,
        source_id: row.get(3)?,
        account_id: row.get(4)?,
        profile_id: row.get(5)?,
        client_version: row.get(6)?,
        protocol_version: row.get(7)?,
        generation: row.get(8)?,
    })
}

pub fn env(db: &Connection, id: &str) -> Result<Option<EnvRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {ENV_COLS} FROM harness_env WHERE id=?"),
            [id],
            env_row,
        )
        .optional()?)
}

/// The first registration for one (source, account, profile) key is the
/// canonical record; later registrations of the same key are aliases that
/// must be normalized before any binding.
pub fn env_canonical(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
) -> Result<Option<EnvRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {ENV_COLS} FROM harness_env WHERE source_id=? AND account_id=? AND profile_id=? ORDER BY rowid LIMIT 1"
            ),
            params![source, account, profile],
            env_row,
        )
        .optional()?)
}

pub fn env_insert(db: &Connection, row: &EnvRow) -> Result<()> {
    db.execute(
        "INSERT INTO harness_env VALUES(?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.revision,
            row.display_name,
            row.source_id,
            row.account_id,
            row.profile_id,
            row.client_version,
            row.protocol_version,
            row.generation
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScopeRow {
    pub id: String,
    pub chat_id: String,
    pub harness_id: String,
    pub selection: i64,
    pub generation: i64,
    pub location_id: Option<String>,
    pub facts: String,
}

pub fn scope(db: &Connection, id: &str) -> Result<Option<ScopeRow>> {
    Ok(db
        .query_row(
            "SELECT id,chat_id,harness_id,selection,generation,location_id,facts FROM harness_scope WHERE id=?",
            [id],
            |row| {
                Ok(ScopeRow {
                    id: row.get(0)?,
                    chat_id: row.get(1)?,
                    harness_id: row.get(2)?,
                    selection: row.get(3)?,
                    generation: row.get(4)?,
                    location_id: row.get(5)?,
                    facts: row.get(6)?,
                })
            },
        )
        .optional()?)
}

/// The newest selection registered for one chat.
pub fn scope_latest(db: &Connection, chat_id: &str) -> Result<Option<ScopeRow>> {
    Ok(db
        .query_row(
            "SELECT id,chat_id,harness_id,selection,generation,location_id,facts FROM harness_scope WHERE chat_id=? ORDER BY selection DESC LIMIT 1",
            [chat_id],
            |row| {
                Ok(ScopeRow {
                    id: row.get(0)?,
                    chat_id: row.get(1)?,
                    harness_id: row.get(2)?,
                    selection: row.get(3)?,
                    generation: row.get(4)?,
                    location_id: row.get(5)?,
                    facts: row.get(6)?,
                })
            },
        )
        .optional()?)
}

pub fn scope_insert(db: &Connection, row: &ScopeRow) -> Result<()> {
    db.execute(
        "INSERT INTO harness_scope VALUES(?,?,?,?,?,?,?)",
        params![
            row.id,
            row.chat_id,
            row.harness_id,
            row.selection,
            row.generation,
            row.location_id,
            row.facts
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapsRow {
    pub id: String,
    pub harness_id: String,
    pub scope_id: String,
    pub revision: i64,
    pub selection: i64,
    pub generation: i64,
    pub observed_at: String,
    pub expires_at: String,
    /// `expires_at` parsed to UTC epoch milliseconds; all gating uses this
    /// integer, never the display text.
    pub expires_at_ms: i64,
    pub complete: bool,
    pub missing: Option<String>,
    pub model_ids: Vec<String>,
    pub actions: Vec<String>,
    pub evidence_id: String,
}

fn caps_row(row: &rusqlite::Row) -> rusqlite::Result<CapsRow> {
    let models: String = row.get(11)?;
    let actions: String = row.get(12)?;
    Ok(CapsRow {
        id: row.get(0)?,
        harness_id: row.get(1)?,
        scope_id: row.get(2)?,
        revision: row.get(3)?,
        selection: row.get(4)?,
        generation: row.get(5)?,
        observed_at: row.get(6)?,
        expires_at: row.get(7)?,
        expires_at_ms: row.get(8)?,
        complete: row.get(9)?,
        missing: row.get(10)?,
        model_ids: serde_json::from_str(&models).unwrap_or_default(),
        actions: serde_json::from_str(&actions).unwrap_or_default(),
        evidence_id: row.get(13)?,
    })
}

const CAPS_COLS: &str = "id,harness_id,scope_id,revision,selection,generation,observed_at,expires_at,expires_at_ms,complete,missing,model_ids,actions,evidence_id";

/// The accepted snapshot with the highest source revision for one scope.
pub fn caps_current(db: &Connection, harness_id: &str, scope_id: &str) -> Result<Option<CapsRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {CAPS_COLS} FROM harness_caps WHERE harness_id=? AND scope_id=? ORDER BY revision DESC LIMIT 1"),
            params![harness_id, scope_id],
            caps_row,
        )
        .optional()?)
}

/// The newest accepted snapshot for one harness regardless of scope, used
/// for the local read view and expiry sweeps.
pub fn caps_latest(db: &Connection, harness_id: &str) -> Result<Option<CapsRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {CAPS_COLS} FROM harness_caps WHERE harness_id=? ORDER BY revision DESC LIMIT 1"),
            [harness_id],
            caps_row,
        )
        .optional()?)
}

pub fn caps_insert(db: &Connection, row: &CapsRow) -> Result<()> {
    db.execute(
        "INSERT INTO harness_caps VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.harness_id,
            row.scope_id,
            row.revision,
            row.selection,
            row.generation,
            row.observed_at,
            row.expires_at,
            row.expires_at_ms,
            row.complete,
            row.missing,
            serde_json::to_string(&row.model_ids)?,
            serde_json::to_string(&row.actions)?,
            row.evidence_id
        ],
    )?;
    Ok(())
}
