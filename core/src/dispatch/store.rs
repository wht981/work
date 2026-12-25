//! Persistence for the dispatch domain on the core's own SQLite connection.
//! The DDL is idempotent and applied inside the caller's transaction on first
//! use. It does not bump `PRAGMA user_version` and does not touch
//! `core/migrations/`; #74 folds these tables into numbered migrations when
//! the module replaces the #13 execution path (see README and task risks).
//!
//! Single-writer truth lives here: `dispatch_run.writer_held` with the
//! partial unique index `dispatch_one_writer`. #74 must connect chat (#66)
//! and the old `attempts.one_writer` fact to this one ledger rather than
//! keeping parallel independent write locks.
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

const DDL: &str = "
CREATE TABLE IF NOT EXISTS dispatch_meta(
  key TEXT PRIMARY KEY,
  value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_scope(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  actor_id TEXT NOT NULL,
  origin_id TEXT NOT NULL,
  action TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  target_id TEXT NOT NULL,
  target_version TEXT NOT NULL,
  content_ref TEXT NOT NULL,
  route_ref TEXT NOT NULL,
  capability_revision INTEGER NOT NULL,
  limits_ref TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  source_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  approval_state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_grant(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  scope_id TEXT NOT NULL,
  scope_revision INTEGER NOT NULL,
  authority_id TEXT NOT NULL,
  permission TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  revoked INTEGER NOT NULL,
  spent_by TEXT
);
CREATE TABLE IF NOT EXISTS dispatch_run(
  id TEXT PRIMARY KEY,
  request_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  state TEXT NOT NULL,
  actor_id TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  grant_id TEXT NOT NULL,
  target_version TEXT NOT NULL,
  origin_id TEXT NOT NULL,
  message_id TEXT,
  chat_id TEXT,
  session_id TEXT,
  harness_id TEXT,
  bot_id TEXT,
  parent_run_id TEXT,
  retry_of TEXT,
  delivery_ids TEXT,
  native_run_id TEXT,
  checked_at TEXT,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  route_ref TEXT NOT NULL,
  generation INTEGER NOT NULL,
  action TEXT NOT NULL,
  created_at TEXT NOT NULL,
  writer_held INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS dispatch_one_writer
  ON dispatch_run(source_id, account_id, profile_id, route_ref)
  WHERE writer_held=1;
CREATE TABLE IF NOT EXISTS dispatch_receipt(
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  native_object TEXT NOT NULL,
  event_id TEXT NOT NULL,
  target_version TEXT NOT NULL,
  kind TEXT NOT NULL,
  evidence_id TEXT NOT NULL,
  observed_at TEXT NOT NULL,
  native_run_id TEXT,
  run_revision INTEGER NOT NULL,
  UNIQUE(source_id, account_id, profile_id, native_object, event_id)
);
CREATE TABLE IF NOT EXISTS dispatch_approval(
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  route_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  item_id TEXT NOT NULL,
  native_approval_id TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  state TEXT NOT NULL,
  decision TEXT,
  UNIQUE(run_id, route_id, generation, item_id, native_approval_id)
);
CREATE TABLE IF NOT EXISTS dispatch_stop(
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  route_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  revision INTEGER NOT NULL,
  state TEXT NOT NULL,
  effects_ref TEXT
);
CREATE TABLE IF NOT EXISTS dispatch_tool_return(
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  call_id TEXT NOT NULL UNIQUE,
  review_run_id TEXT NOT NULL,
  delivery_id TEXT NOT NULL,
  version TEXT NOT NULL,
  route_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  revision INTEGER NOT NULL,
  state TEXT NOT NULL,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_request(
  request_id TEXT PRIMARY KEY,
  action TEXT NOT NULL,
  source_id TEXT NOT NULL,
  actor_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  params TEXT NOT NULL,
  outcome TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_read_grant(
  id TEXT PRIMARY KEY,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  revoked INTEGER NOT NULL,
  revision INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_generation(
  route_ref TEXT PRIMARY KEY,
  generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_target(
  target_id TEXT PRIMARY KEY,
  current_version TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_scope_limit(
  scope_id TEXT PRIMARY KEY,
  remaining INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_budget_pool(
  pool_id TEXT PRIMARY KEY,
  remaining INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_scope_pool(
  scope_id TEXT PRIMARY KEY,
  pool_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_waiting_call(
  call_id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  route_id TEXT NOT NULL,
  generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_event(
  event_id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  kind TEXT NOT NULL,
  payload TEXT NOT NULL
);
";

/// Idempotent module DDL, applied inside the caller's transaction.
pub fn ensure(db: &Connection) -> Result<()> {
    db.execute_batch(DDL)?;
    Ok(())
}

pub fn next_id(db: &Connection, kind: &str, prefix: &str) -> Result<String> {
    db.execute(
        "INSERT INTO dispatch_meta VALUES(?,1) ON CONFLICT(key) DO UPDATE SET value=value+1",
        [kind],
    )?;
    let value: i64 = db.query_row(
        "SELECT value FROM dispatch_meta WHERE key=?",
        [kind],
        |row| row.get(0),
    )?;
    Ok(format!("{prefix}-{value}"))
}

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

#[derive(Clone, Debug, PartialEq)]
pub struct RunRow {
    pub id: String,
    pub request_id: String,
    pub revision: i64,
    pub state: String,
    pub actor_id: String,
    pub scope_id: String,
    pub grant_id: String,
    pub target_version: String,
    pub origin_id: String,
    pub message_id: Option<String>,
    pub chat_id: Option<String>,
    pub session_id: Option<String>,
    pub harness_id: Option<String>,
    pub bot_id: Option<String>,
    pub parent_run_id: Option<String>,
    pub retry_of: Option<String>,
    pub delivery_ids: Option<Vec<String>>,
    pub native_run_id: Option<String>,
    pub checked_at: Option<String>,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub route_ref: String,
    pub generation: i64,
    pub action: String,
    pub created_at: String,
    pub writer_held: bool,
}

const RUN_COLS: &str = "id,request_id,revision,state,actor_id,scope_id,grant_id,target_version,origin_id,message_id,chat_id,session_id,harness_id,bot_id,parent_run_id,retry_of,delivery_ids,native_run_id,checked_at,source_id,account_id,profile_id,route_ref,generation,action,created_at,writer_held";

fn run_row(row: &rusqlite::Row) -> rusqlite::Result<RunRow> {
    let delivery_ids: Option<String> = row.get(16)?;
    Ok(RunRow {
        id: row.get(0)?,
        request_id: row.get(1)?,
        revision: row.get(2)?,
        state: row.get(3)?,
        actor_id: row.get(4)?,
        scope_id: row.get(5)?,
        grant_id: row.get(6)?,
        target_version: row.get(7)?,
        origin_id: row.get(8)?,
        message_id: row.get(9)?,
        chat_id: row.get(10)?,
        session_id: row.get(11)?,
        harness_id: row.get(12)?,
        bot_id: row.get(13)?,
        parent_run_id: row.get(14)?,
        retry_of: row.get(15)?,
        delivery_ids: delivery_ids.and_then(|s| serde_json::from_str(&s).ok()),
        native_run_id: row.get(17)?,
        checked_at: row.get(18)?,
        source_id: row.get(19)?,
        account_id: row.get(20)?,
        profile_id: row.get(21)?,
        route_ref: row.get(22)?,
        generation: row.get(23)?,
        action: row.get(24)?,
        created_at: row.get(25)?,
        writer_held: row.get(26)?,
    })
}

pub fn run(db: &Connection, id: &str) -> Result<Option<RunRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {RUN_COLS} FROM dispatch_run WHERE id=?"),
            [id],
            run_row,
        )
        .optional()?)
}

pub fn run_insert(db: &Connection, row: &RunRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_run VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.request_id,
            row.revision,
            row.state,
            row.actor_id,
            row.scope_id,
            row.grant_id,
            row.target_version,
            row.origin_id,
            row.message_id,
            row.chat_id,
            row.session_id,
            row.harness_id,
            row.bot_id,
            row.parent_run_id,
            row.retry_of,
            row.delivery_ids
                .as_ref()
                .map(|v| serde_json::to_string(v))
                .transpose()?,
            row.native_run_id,
            row.checked_at,
            row.source_id,
            row.account_id,
            row.profile_id,
            row.route_ref,
            row.generation,
            row.action,
            row.created_at,
            row.writer_held,
        ],
    )?;
    Ok(())
}

pub fn run_update_state(
    db: &Connection,
    id: &str,
    state: &str,
    revision: i64,
    writer_held: bool,
    native_run_id: Option<&str>,
    checked_at: Option<&str>,
) -> Result<()> {
    db.execute(
        "UPDATE dispatch_run SET state=?, revision=?, writer_held=?, native_run_id=COALESCE(?, native_run_id), checked_at=COALESCE(?, checked_at) WHERE id=?",
        params![state, revision, writer_held, native_run_id, checked_at, id],
    )?;
    Ok(())
}

pub fn run_release_writer(db: &Connection, id: &str) -> Result<()> {
    db.execute("UPDATE dispatch_run SET writer_held=0 WHERE id=?", [id])?;
    Ok(())
}

/// A run holds the logical writer while `writer_held=1`.
/// Trusted seam for #71/#74: freeze the direct origin/retry reference of an
/// already registered run. No public action accepts parentRunId/retryOf.
pub fn run_link_origin(
    db: &Connection,
    child_run_id: &str,
    parent_run_id: &str,
    retry_of: Option<&str>,
) -> Result<()> {
    db.execute(
        "UPDATE dispatch_run SET parent_run_id=?, retry_of=COALESCE(?, retry_of) WHERE id=?",
        params![parent_run_id, retry_of, child_run_id],
    )?;
    Ok(())
}

pub fn writer_by_route(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    route: &str,
) -> Result<bool> {
    Ok(db
        .prepare(
            "SELECT 1 FROM dispatch_run WHERE source_id=? AND account_id=? AND profile_id=? AND route_ref=? AND writer_held=1",
        )?
        .exists(params![source, account, profile, route])?)
}

/// An overlapping logical action by the same account/profile also blocks.
pub fn writer_by_action(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    action: &str,
) -> Result<bool> {
    Ok(db
        .prepare(
            "SELECT 1 FROM dispatch_run WHERE source_id=? AND account_id=? AND profile_id=? AND action=? AND writer_held=1",
        )?
        .exists(params![source, account, profile, action])?)
}

pub fn pending_approval(db: &Connection, run_id: &str) -> Result<bool> {
    Ok(db
        .prepare(
            "SELECT 1 FROM dispatch_approval WHERE run_id=? AND state IN ('pending','unknown')",
        )?
        .exists([run_id])?)
}

/// Release the logical writer once the run is terminal and no approval is
/// still pending or unknown.
pub fn release_writer_if_idle(db: &Connection, run_id: &str) -> Result<()> {
    let Some(run) = run(db, run_id)? else {
        return Ok(());
    };
    if !matches!(run.state.as_str(), "succeeded" | "failed" | "interrupted") {
        return Ok(());
    }
    if pending_approval(db, run_id)? {
        return Ok(());
    }
    if run.writer_held {
        run_release_writer(db, run_id)?;
    }
    Ok(())
}

pub fn runs_by_message(db: &Connection, message_id: &str) -> Result<Vec<RunRow>> {
    let mut stmt = db.prepare(&format!(
        "SELECT {RUN_COLS} FROM dispatch_run WHERE message_id=? ORDER BY rowid"
    ))?;
    let rows = stmt.query_map([message_id], run_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn followup_runs(db: &Connection, run_id: &str) -> Result<Vec<RunRow>> {
    let mut stmt = db.prepare(&format!(
        "SELECT {RUN_COLS} FROM dispatch_run WHERE retry_of=? OR parent_run_id=? ORDER BY rowid"
    ))?;
    let rows = stmt.query_map(params![run_id, run_id], run_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReceiptRow {
    pub id: String,
    pub run_id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub native_object: String,
    pub event_id: String,
    pub target_version: String,
    pub kind: String,
    pub evidence_id: String,
    pub observed_at: String,
    pub native_run_id: Option<String>,
    pub run_revision: i64,
}

const RECEIPT_COLS: &str = "id,run_id,source_id,account_id,profile_id,native_object,event_id,target_version,kind,evidence_id,observed_at,native_run_id,run_revision";

fn receipt_row(row: &rusqlite::Row) -> rusqlite::Result<ReceiptRow> {
    Ok(ReceiptRow {
        id: row.get(0)?,
        run_id: row.get(1)?,
        source_id: row.get(2)?,
        account_id: row.get(3)?,
        profile_id: row.get(4)?,
        native_object: row.get(5)?,
        event_id: row.get(6)?,
        target_version: row.get(7)?,
        kind: row.get(8)?,
        evidence_id: row.get(9)?,
        observed_at: row.get(10)?,
        native_run_id: row.get(11)?,
        run_revision: row.get(12)?,
    })
}

pub fn receipt_by_key(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    native_object: &str,
    event_id: &str,
) -> Result<Option<ReceiptRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {RECEIPT_COLS} FROM dispatch_receipt WHERE source_id=? AND account_id=? AND profile_id=? AND native_object=? AND event_id=?"
            ),
            params![source, account, profile, native_object, event_id],
            receipt_row,
        )
        .optional()?)
}

pub fn receipt_insert(db: &Connection, row: &ReceiptRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_receipt VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.run_id,
            row.source_id,
            row.account_id,
            row.profile_id,
            row.native_object,
            row.event_id,
            row.target_version,
            row.kind,
            row.evidence_id,
            row.observed_at,
            row.native_run_id,
            row.run_revision,
        ],
    )?;
    Ok(())
}

pub fn receipts_for_run(db: &Connection, run_id: &str) -> Result<Vec<ReceiptRow>> {
    let mut stmt = db.prepare(&format!(
        "SELECT {RECEIPT_COLS} FROM dispatch_receipt WHERE run_id=? ORDER BY rowid"
    ))?;
    let rows = stmt.query_map([run_id], receipt_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalRow {
    pub id: String,
    pub run_id: String,
    pub revision: i64,
    pub route_id: String,
    pub generation: i64,
    pub item_id: String,
    pub native_approval_id: String,
    pub scope_id: String,
    pub expires_at: String,
    pub expires_at_ms: i64,
    pub state: String,
    pub decision: Option<String>,
}

const APPROVAL_COLS: &str = "id,run_id,revision,route_id,generation,item_id,native_approval_id,scope_id,expires_at,expires_at_ms,state,decision";

fn approval_row(row: &rusqlite::Row) -> rusqlite::Result<ApprovalRow> {
    Ok(ApprovalRow {
        id: row.get(0)?,
        run_id: row.get(1)?,
        revision: row.get(2)?,
        route_id: row.get(3)?,
        generation: row.get(4)?,
        item_id: row.get(5)?,
        native_approval_id: row.get(6)?,
        scope_id: row.get(7)?,
        expires_at: row.get(8)?,
        expires_at_ms: row.get(9)?,
        state: row.get(10)?,
        decision: row.get(11)?,
    })
}

pub fn approval(db: &Connection, id: &str) -> Result<Option<ApprovalRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {APPROVAL_COLS} FROM dispatch_approval WHERE id=?"),
            [id],
            approval_row,
        )
        .optional()?)
}

pub fn approval_by_key(
    db: &Connection,
    run_id: &str,
    route_id: &str,
    generation: i64,
    item_id: &str,
    native_approval_id: &str,
) -> Result<Option<ApprovalRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {APPROVAL_COLS} FROM dispatch_approval WHERE run_id=? AND route_id=? AND generation=? AND item_id=? AND native_approval_id=?"
            ),
            params![run_id, route_id, generation, item_id, native_approval_id],
            approval_row,
        )
        .optional()?)
}

pub fn approval_insert(db: &Connection, row: &ApprovalRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_approval VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.run_id,
            row.revision,
            row.route_id,
            row.generation,
            row.item_id,
            row.native_approval_id,
            row.scope_id,
            row.expires_at,
            row.expires_at_ms,
            row.state,
            row.decision,
        ],
    )?;
    Ok(())
}

pub fn approval_update(
    db: &Connection,
    id: &str,
    state: &str,
    revision: i64,
    decision: Option<&str>,
) -> Result<()> {
    db.execute(
        "UPDATE dispatch_approval SET state=?, revision=?, decision=COALESCE(?, decision) WHERE id=?",
        params![state, revision, decision, id],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct StopRow {
    pub id: String,
    pub run_id: String,
    pub route_id: String,
    pub generation: i64,
    pub revision: i64,
    pub state: String,
    pub effects_ref: Option<String>,
}

const STOP_COLS: &str = "id,run_id,route_id,generation,revision,state,effects_ref";

fn stop_row(row: &rusqlite::Row) -> rusqlite::Result<StopRow> {
    Ok(StopRow {
        id: row.get(0)?,
        run_id: row.get(1)?,
        route_id: row.get(2)?,
        generation: row.get(3)?,
        revision: row.get(4)?,
        state: row.get(5)?,
        effects_ref: row.get(6)?,
    })
}

pub fn stop(db: &Connection, id: &str) -> Result<Option<StopRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {STOP_COLS} FROM dispatch_stop WHERE id=?"),
            [id],
            stop_row,
        )
        .optional()?)
}

pub fn stop_for_run(db: &Connection, run_id: &str) -> Result<Option<StopRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {STOP_COLS} FROM dispatch_stop WHERE run_id=? ORDER BY rowid DESC LIMIT 1"
            ),
            [run_id],
            stop_row,
        )
        .optional()?)
}

pub fn stop_insert(db: &Connection, row: &StopRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_stop VALUES(?,?,?,?,?,?,?)",
        params![
            row.id,
            row.run_id,
            row.route_id,
            row.generation,
            row.revision,
            row.state,
            row.effects_ref,
        ],
    )?;
    Ok(())
}

pub fn stop_update(
    db: &Connection,
    id: &str,
    state: &str,
    revision: i64,
    effects_ref: Option<&str>,
) -> Result<()> {
    db.execute(
        "UPDATE dispatch_stop SET state=?, revision=?, effects_ref=COALESCE(?, effects_ref) WHERE id=?",
        params![state, revision, effects_ref, id],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolReturnRow {
    pub id: String,
    pub run_id: String,
    pub call_id: String,
    pub review_run_id: String,
    pub delivery_id: String,
    pub version: String,
    pub route_id: String,
    pub generation: i64,
    pub revision: i64,
    pub state: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
}

const RETURN_COLS: &str = "id,run_id,call_id,review_run_id,delivery_id,version,route_id,generation,revision,state,source_id,account_id,profile_id";

fn return_row(row: &rusqlite::Row) -> rusqlite::Result<ToolReturnRow> {
    Ok(ToolReturnRow {
        id: row.get(0)?,
        run_id: row.get(1)?,
        call_id: row.get(2)?,
        review_run_id: row.get(3)?,
        delivery_id: row.get(4)?,
        version: row.get(5)?,
        route_id: row.get(6)?,
        generation: row.get(7)?,
        revision: row.get(8)?,
        state: row.get(9)?,
        source_id: row.get(10)?,
        account_id: row.get(11)?,
        profile_id: row.get(12)?,
    })
}

pub fn tool_return(db: &Connection, id: &str) -> Result<Option<ToolReturnRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {RETURN_COLS} FROM dispatch_tool_return WHERE id=?"),
            [id],
            return_row,
        )
        .optional()?)
}

pub fn tool_return_by_call(db: &Connection, call_id: &str) -> Result<Option<ToolReturnRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {RETURN_COLS} FROM dispatch_tool_return WHERE call_id=?"),
            [call_id],
            return_row,
        )
        .optional()?)
}

pub fn tool_return_insert(db: &Connection, row: &ToolReturnRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_tool_return VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.run_id,
            row.call_id,
            row.review_run_id,
            row.delivery_id,
            row.version,
            row.route_id,
            row.generation,
            row.revision,
            row.state,
            row.source_id,
            row.account_id,
            row.profile_id,
        ],
    )?;
    Ok(())
}

pub fn tool_return_update(db: &Connection, id: &str, state: &str, revision: i64) -> Result<()> {
    db.execute(
        "UPDATE dispatch_tool_return SET state=?, revision=? WHERE id=?",
        params![state, revision, id],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct RequestRow {
    pub request_id: String,
    pub action: String,
    pub source_id: String,
    pub actor_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub params: String,
    pub outcome: String,
}

pub fn request(db: &Connection, request_id: &str) -> Result<Option<RequestRow>> {
    Ok(db
        .query_row(
            "SELECT request_id,action,source_id,actor_id,account_id,profile_id,params,outcome FROM dispatch_request WHERE request_id=?",
            [request_id],
            |row| {
                Ok(RequestRow {
                    request_id: row.get(0)?,
                    action: row.get(1)?,
                    source_id: row.get(2)?,
                    actor_id: row.get(3)?,
                    account_id: row.get(4)?,
                    profile_id: row.get(5)?,
                    params: row.get(6)?,
                    outcome: row.get(7)?,
                })
            },
        )
        .optional()?)
}

pub fn request_insert(db: &Connection, row: &RequestRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_request VALUES(?,?,?,?,?,?,?,?)",
        params![
            row.request_id,
            row.action,
            row.source_id,
            row.actor_id,
            row.account_id,
            row.profile_id,
            row.params,
            row.outcome,
        ],
    )?;
    Ok(())
}

pub fn request_finish(db: &Connection, request_id: &str, outcome: &str) -> Result<()> {
    db.execute(
        "UPDATE dispatch_request SET outcome=? WHERE request_id=?",
        params![outcome, request_id],
    )?;
    Ok(())
}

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
    let next = current + 1;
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

#[derive(Clone, Debug, PartialEq)]
pub struct WaitingCallRow {
    pub call_id: String,
    pub run_id: String,
    pub route_id: String,
    pub generation: i64,
}

pub fn waiting_call(db: &Connection, call_id: &str) -> Result<Option<WaitingCallRow>> {
    Ok(db
        .query_row(
            "SELECT call_id,run_id,route_id,generation FROM dispatch_waiting_call WHERE call_id=?",
            [call_id],
            |row| {
                Ok(WaitingCallRow {
                    call_id: row.get(0)?,
                    run_id: row.get(1)?,
                    route_id: row.get(2)?,
                    generation: row.get(3)?,
                })
            },
        )
        .optional()?)
}

pub fn waiting_call_insert(db: &Connection, row: &WaitingCallRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_waiting_call VALUES(?,?,?,?)",
        params![row.call_id, row.run_id, row.route_id, row.generation],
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
        "INSERT INTO dispatch_event VALUES(?,?,?,?)",
        params![row.event_id, row.revision, row.kind, row.payload],
    )?;
    Ok(())
}

pub fn events(db: &Connection) -> Result<Vec<EventRow>> {
    let mut stmt =
        db.prepare("SELECT event_id,revision,kind,payload FROM dispatch_event ORDER BY rowid")?;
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
