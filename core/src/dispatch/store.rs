//! SQLite storage on the single Core connection. Migration 004 owns the schema.
//! The defensive DDL below remains idempotent. Writer checks also consult
//! crate::ledger in the same Immediate transaction.
use anyhow::Result;
use rusqlite::Connection;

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

mod grants;
pub(super) use grants::{
    disclose_grant, grant, grant_for_scope, grant_insert, grant_revoke, grant_spend,
    grants_for_scope, scope, scope_insert, scope_limit, scope_limit_decrement, scope_limit_set,
    scope_set_approval_state, GrantRow, ScopeRow,
};
mod runs;
pub(super) use runs::{
    followup_runs, pending_approval, receipt_by_key, receipt_insert, receipts_for_run,
    release_writer_if_idle, run, run_insert, run_link_origin, run_update_state, runs_by_message,
    writer_by_action, writer_by_route, ReceiptRow, RunRow,
};
mod controls;
pub(super) use controls::{
    approval, approval_by_key, approval_insert, approval_update, stop, stop_for_run, stop_insert,
    stop_update, tool_return, tool_return_by_call, tool_return_insert, tool_return_update,
    waiting_call, waiting_call_insert, ApprovalRow, StopRow, ToolReturnRow, WaitingCallRow,
};
mod access;
pub(super) use access::{
    generation, generation_advance, generation_set, read_grant, read_grant_effective,
    read_grant_insert, read_grant_revoke, read_grant_revoke_subject, target_set, target_version,
    ReadGrantRow,
};
mod journal;
pub(super) use journal::{
    event_insert, events, request, request_finish, request_insert, EventRow, RequestRow,
};
