//! Persistence for the harness domain on the core's own SQLite connection.
//! The DDL is idempotent and applied inside the module's own transaction on
//! first use. It does not bump `PRAGMA user_version` and does not touch
//! `core/migrations/`; #74 folds these tables into the numbered migrations
//! when the module is wired into the core (see task #69 risks).
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

const DDL: &str = "
CREATE TABLE IF NOT EXISTS harness_meta(
  key TEXT PRIMARY KEY,
  value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_env(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  display_name TEXT NOT NULL,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  client_version TEXT NOT NULL,
  protocol_version TEXT NOT NULL,
  generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_scope(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  selection INTEGER NOT NULL,
  generation INTEGER NOT NULL,
  location_id TEXT,
  facts TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_caps(
  id TEXT PRIMARY KEY,
  harness_id TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  selection INTEGER NOT NULL,
  generation INTEGER NOT NULL,
  observed_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  complete INTEGER NOT NULL,
  missing TEXT,
  model_ids TEXT NOT NULL,
  actions TEXT NOT NULL,
  evidence_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_session(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  state TEXT NOT NULL,
  source_session_id TEXT,
  cutoff_id TEXT,
  native_key TEXT UNIQUE
);
CREATE TABLE IF NOT EXISTS harness_intent(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  mode TEXT NOT NULL,
  source_session_id TEXT,
  cutoff_id TEXT,
  scope_id TEXT NOT NULL,
  run_id TEXT,
  state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_route(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  mode TEXT NOT NULL,
  selection INTEGER NOT NULL,
  scope_id TEXT NOT NULL,
  capabilities_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  model_id TEXT,
  session_id TEXT,
  source_session_id TEXT,
  cutoff_id TEXT,
  material_ids TEXT NOT NULL,
  differences TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_read_grant(
  id TEXT PRIMARY KEY,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  revoked INTEGER NOT NULL,
  revision INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_read_log(
  request_id TEXT PRIMARY KEY,
  action TEXT NOT NULL,
  params TEXT NOT NULL,
  outcome TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_subscription(
  id TEXT PRIMARY KEY,
  request_id TEXT NOT NULL,
  session_id TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  until TEXT NOT NULL,
  until_ms INTEGER NOT NULL,
  generation INTEGER NOT NULL,
  handle TEXT,
  state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_writer(
  native_key TEXT PRIMARY KEY,
  request_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_event(
  event_id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  kind TEXT NOT NULL,
  payload TEXT NOT NULL
);
";

/// Idempotent module DDL, applied inside the caller's transaction so a
/// failed first use leaves no partial layout behind.
pub fn ensure(db: &Connection) -> Result<()> {
    db.execute_batch(DDL)?;
    Ok(())
}

pub fn next_id(db: &Connection, kind: &str, prefix: &str) -> Result<String> {
    db.execute(
        "INSERT INTO harness_meta VALUES(?,1) ON CONFLICT(key) DO UPDATE SET value=value+1",
        [kind],
    )?;
    let value: i64 = db.query_row(
        "SELECT value FROM harness_meta WHERE key=?",
        [kind],
        |row| row.get(0),
    )?;
    Ok(format!("{prefix}-{value}"))
}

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

#[derive(Clone, Debug, PartialEq)]
pub struct SessionRow {
    pub id: String,
    pub chat_id: String,
    pub harness_id: String,
    pub revision: i64,
    pub state: String,
    pub source_session_id: Option<String>,
    pub cutoff_id: Option<String>,
    pub native_key: Option<String>,
}

fn session_row(row: &rusqlite::Row) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        id: row.get(0)?,
        chat_id: row.get(1)?,
        harness_id: row.get(2)?,
        revision: row.get(3)?,
        state: row.get(4)?,
        source_session_id: row.get(5)?,
        cutoff_id: row.get(6)?,
        native_key: row.get(7)?,
    })
}

const SESSION_COLS: &str =
    "id,chat_id,harness_id,revision,state,source_session_id,cutoff_id,native_key";

pub fn session(db: &Connection, id: &str) -> Result<Option<SessionRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {SESSION_COLS} FROM harness_session WHERE id=?"),
            [id],
            session_row,
        )
        .optional()?)
}

pub fn session_by_native_key(db: &Connection, key: &str) -> Result<Option<SessionRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {SESSION_COLS} FROM harness_session WHERE native_key=?"),
            [key],
            session_row,
        )
        .optional()?)
}

pub fn sessions_for_chat(db: &Connection, chat_id: &str) -> Result<Vec<SessionRow>> {
    let mut stmt = db.prepare(&format!(
        "SELECT {SESSION_COLS} FROM harness_session WHERE chat_id=? ORDER BY rowid"
    ))?;
    let rows = stmt.query_map([chat_id], session_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn session_insert(db: &Connection, row: &SessionRow) -> Result<()> {
    db.execute(
        "INSERT INTO harness_session VALUES(?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.chat_id,
            row.harness_id,
            row.revision,
            row.state,
            row.source_session_id,
            row.cutoff_id,
            row.native_key
        ],
    )?;
    Ok(())
}

pub fn session_set_state(db: &Connection, id: &str, state: &str, revision: i64) -> Result<()> {
    db.execute(
        "UPDATE harness_session SET state=?, revision=? WHERE id=?",
        params![state, revision, id],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct IntentRow {
    pub id: String,
    pub chat_id: String,
    pub harness_id: String,
    pub mode: String,
    pub source_session_id: Option<String>,
    pub cutoff_id: Option<String>,
    pub scope_id: String,
    pub run_id: Option<String>,
    pub state: String,
}

pub fn intent(db: &Connection, id: &str) -> Result<Option<IntentRow>> {
    Ok(db
        .query_row(
            "SELECT id,chat_id,harness_id,mode,source_session_id,cutoff_id,scope_id,run_id,state FROM harness_intent WHERE id=?",
            [id],
            |row| {
                Ok(IntentRow {
                    id: row.get(0)?,
                    chat_id: row.get(1)?,
                    harness_id: row.get(2)?,
                    mode: row.get(3)?,
                    source_session_id: row.get(4)?,
                    cutoff_id: row.get(5)?,
                    scope_id: row.get(6)?,
                    run_id: row.get(7)?,
                    state: row.get(8)?,
                })
            },
        )
        .optional()?)
}

pub fn intent_insert(db: &Connection, row: &IntentRow) -> Result<()> {
    db.execute(
        "INSERT INTO harness_intent VALUES(?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.chat_id,
            row.harness_id,
            row.mode,
            row.source_session_id,
            row.cutoff_id,
            row.scope_id,
            row.run_id,
            row.state
        ],
    )?;
    Ok(())
}

pub fn intent_set_state(
    db: &Connection,
    id: &str,
    state: &str,
    run_id: Option<&str>,
) -> Result<()> {
    db.execute(
        "UPDATE harness_intent SET state=?2, run_id=COALESCE(?3, run_id) WHERE id=?1",
        params![id, state, run_id],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct RouteRow {
    pub id: String,
    pub chat_id: String,
    pub harness_id: String,
    pub mode: String,
    pub selection: i64,
    pub scope_id: String,
    pub capabilities_id: String,
    pub generation: i64,
    pub model_id: Option<String>,
    pub session_id: Option<String>,
    pub source_session_id: Option<String>,
    pub cutoff_id: Option<String>,
    pub material_ids: Vec<String>,
    pub differences: Vec<String>,
}

pub fn route(db: &Connection, id: &str) -> Result<Option<RouteRow>> {
    Ok(db
        .query_row(
            "SELECT id,chat_id,harness_id,mode,selection,scope_id,capabilities_id,generation,model_id,session_id,source_session_id,cutoff_id,material_ids,differences FROM harness_route WHERE id=?",
            [id],
            |row| {
                let materials: String = row.get(12)?;
                let differences: String = row.get(13)?;
                Ok(RouteRow {
                    id: row.get(0)?,
                    chat_id: row.get(1)?,
                    harness_id: row.get(2)?,
                    mode: row.get(3)?,
                    selection: row.get(4)?,
                    scope_id: row.get(5)?,
                    capabilities_id: row.get(6)?,
                    generation: row.get(7)?,
                    model_id: row.get(8)?,
                    session_id: row.get(9)?,
                    source_session_id: row.get(10)?,
                    cutoff_id: row.get(11)?,
                    material_ids: serde_json::from_str(&materials).unwrap_or_default(),
                    differences: serde_json::from_str(&differences).unwrap_or_default(),
                })
            },
        )
        .optional()?)
}

pub fn route_insert(db: &Connection, row: &RouteRow) -> Result<()> {
    db.execute(
        "INSERT INTO harness_route VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.chat_id,
            row.harness_id,
            row.mode,
            row.selection,
            row.scope_id,
            row.capabilities_id,
            row.generation,
            row.model_id,
            row.session_id,
            row.source_session_id,
            row.cutoff_id,
            serde_json::to_string(&row.material_ids)?,
            serde_json::to_string(&row.differences)?
        ],
    )?;
    Ok(())
}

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

#[derive(Clone, Debug, PartialEq)]
pub struct ReadLogRow {
    pub request_id: String,
    pub action: String,
    pub params: String,
    pub outcome: String,
}

pub fn read_log(db: &Connection, request_id: &str) -> Result<Option<ReadLogRow>> {
    Ok(db
        .query_row(
            "SELECT request_id,action,params,outcome FROM harness_read_log WHERE request_id=?",
            [request_id],
            |row| {
                Ok(ReadLogRow {
                    request_id: row.get(0)?,
                    action: row.get(1)?,
                    params: row.get(2)?,
                    outcome: row.get(3)?,
                })
            },
        )
        .optional()?)
}

pub fn read_log_insert(db: &Connection, row: &ReadLogRow) -> Result<()> {
    db.execute(
        "INSERT INTO harness_read_log VALUES(?,?,?,?)",
        params![row.request_id, row.action, row.params, row.outcome],
    )?;
    Ok(())
}

pub fn read_log_finish(db: &Connection, request_id: &str, outcome: &str) -> Result<()> {
    db.execute(
        "UPDATE harness_read_log SET outcome=? WHERE request_id=?",
        params![outcome, request_id],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubscriptionRow {
    pub id: String,
    pub request_id: String,
    pub session_id: String,
    pub scope_id: String,
    pub until: String,
    /// `until` parsed to UTC epoch milliseconds; all gating uses this
    /// integer, never the display text.
    pub until_ms: i64,
    pub generation: i64,
    pub handle: Option<String>,
    pub state: String,
}

fn subscription_row(row: &rusqlite::Row) -> rusqlite::Result<SubscriptionRow> {
    Ok(SubscriptionRow {
        id: row.get(0)?,
        request_id: row.get(1)?,
        session_id: row.get(2)?,
        scope_id: row.get(3)?,
        until: row.get(4)?,
        until_ms: row.get(5)?,
        generation: row.get(6)?,
        handle: row.get(7)?,
        state: row.get(8)?,
    })
}

const SUBSCRIPTION_COLS: &str =
    "id,request_id,session_id,scope_id,until,until_ms,generation,handle,state";

pub fn subscription(db: &Connection, id: &str) -> Result<Option<SubscriptionRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {SUBSCRIPTION_COLS} FROM harness_subscription WHERE id=?"),
            [id],
            subscription_row,
        )
        .optional()?)
}

pub fn subscription_insert(db: &Connection, row: &SubscriptionRow) -> Result<()> {
    db.execute(
        "INSERT INTO harness_subscription VALUES(?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.request_id,
            row.session_id,
            row.scope_id,
            row.until,
            row.until_ms,
            row.generation,
            row.handle,
            row.state
        ],
    )?;
    Ok(())
}

pub fn subscription_set_state(db: &Connection, id: &str, state: &str) -> Result<()> {
    db.execute(
        "UPDATE harness_subscription SET state=? WHERE id=?",
        params![state, id],
    )?;
    Ok(())
}

/// Stop a subscription and clear its external handle atomically, so a
/// handle is handed to the port exactly once.
pub fn subscription_set_state_clear_handle(db: &Connection, id: &str, state: &str) -> Result<()> {
    db.execute(
        "UPDATE harness_subscription SET state=?, handle=NULL WHERE id=?",
        params![state, id],
    )?;
    Ok(())
}

/// Stopped subscriptions whose external handle was kept because the caller
/// had no port at stop time; a later port-equipped sweep releases them.
pub fn stopped_subscription_handles(db: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt = db.prepare(
        "SELECT id,handle FROM harness_subscription WHERE state!='active' AND handle IS NOT NULL",
    )?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Active subscriptions for sessions of one harness generation, used when a
/// connection or instance generation ends.
pub fn subscriptions_of_harness(db: &Connection, harness_id: &str) -> Result<Vec<SubscriptionRow>> {
    let mut stmt = db.prepare(&format!(
        "SELECT s.id,s.request_id,s.session_id,s.scope_id,s.until,s.until_ms,s.generation,s.handle,s.state FROM harness_subscription s JOIN harness_session e ON e.id=s.session_id WHERE e.harness_id=? AND s.state='active'"
    ))?;
    let rows = stmt.query_map([harness_id], subscription_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn writer_held(db: &Connection, native_key: &str) -> Result<bool> {
    Ok(db
        .prepare("SELECT 1 FROM harness_writer WHERE native_key=?")?
        .exists([native_key])?)
}

pub fn writer_set(db: &Connection, native_key: &str, request_id: &str) -> Result<()> {
    db.execute(
        "INSERT INTO harness_writer VALUES(?,?) ON CONFLICT(native_key) DO UPDATE SET request_id=excluded.request_id",
        params![native_key, request_id],
    )?;
    Ok(())
}

pub fn writer_clear(db: &Connection, native_key: &str) -> Result<()> {
    db.execute(
        "DELETE FROM harness_writer WHERE native_key=?",
        [native_key],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct EventRow {
    pub event_id: String,
    pub revision: i64,
    pub kind: String,
    pub payload: String,
}

pub fn event_insert(db: &Connection, row: &EventRow) -> Result<()> {
    db.execute(
        "INSERT INTO harness_event VALUES(?,?,?,?)",
        params![row.event_id, row.revision, row.kind, row.payload],
    )?;
    Ok(())
}

pub fn events(db: &Connection) -> Result<Vec<EventRow>> {
    let mut stmt =
        db.prepare("SELECT event_id,revision,kind,payload FROM harness_event ORDER BY rowid")?;
    let rows = stmt.query_map([], |row| {
        Ok(EventRow {
            event_id: row.get(0)?,
            revision: row.get(1)?,
            kind: row.get(2)?,
            payload: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
