//! Persistence for the harness domain on the core's own SQLite connection.
//! The DDL is idempotent and applied inside the module's own transaction on
//! first use. It does not bump `PRAGMA user_version` and does not touch
//! `core/migrations/`; #74 folds these tables into the numbered migrations
//! when the module is wired into the core (see task #69 risks).
use anyhow::Result;
use rusqlite::{params, Connection};

pub(super) mod grants;
pub(super) mod reads;
pub(super) mod registry;
pub(super) mod sessions;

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
