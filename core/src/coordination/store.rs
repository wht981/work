//! SQLite persistence for coordination on the caller's Core connection.
//! Idempotent DDL only; never bumps `PRAGMA user_version` and never touches
//! `core/migrations/` (folded into numbered migrations by #74).

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};

pub(super) mod bots;
pub(super) mod directors;
pub(super) mod journal;
pub(super) mod links;
pub(super) mod members;
pub(super) mod memory;
pub(super) mod previews;
pub(super) mod proposals;
pub(super) mod returns;

#[cfg(test)]
pub(super) use {journal::request, links::step_run, proposals::step, returns::return_by_step};

const DDL: &str = r#"
CREATE TABLE IF NOT EXISTS coordination_meta(
  key TEXT PRIMARY KEY,
  value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_team(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  owner_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_bot(
  id TEXT PRIMARY KEY,
  owner_id TEXT NOT NULL,
  name TEXT NOT NULL,
  revision INTEGER NOT NULL,
  config_version INTEGER NOT NULL,
  state TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_bot_config(
  bot_id TEXT NOT NULL,
  version INTEGER NOT NULL,
  duty TEXT NOT NULL,
  skill_refs TEXT NOT NULL,
  tools TEXT NOT NULL,
  harness_id TEXT,
  model_ref TEXT,
  created_at TEXT NOT NULL,
  PRIMARY KEY(bot_id, version)
);
CREATE TABLE IF NOT EXISTS coordination_participation(
  subject_kind TEXT NOT NULL,
  subject_id TEXT NOT NULL,
  container_kind TEXT NOT NULL,
  container_id TEXT NOT NULL,
  present INTEGER NOT NULL,
  revision INTEGER NOT NULL,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL,
  PRIMARY KEY(subject_kind, subject_id, container_kind, container_id)
);
CREATE INDEX IF NOT EXISTS coordination_part_container
  ON coordination_participation(container_kind, container_id);
CREATE TABLE IF NOT EXISTS coordination_memory(
  id TEXT PRIMARY KEY,
  bot_id TEXT NOT NULL,
  source_ref TEXT NOT NULL,
  scope_ref TEXT NOT NULL,
  content_ref TEXT,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  revision INTEGER NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0,
  source_revoked INTEGER NOT NULL DEFAULT 0,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS coordination_memory_bot ON coordination_memory(bot_id);
CREATE TABLE IF NOT EXISTS coordination_director(
  user_id TEXT NOT NULL,
  scope_ref TEXT NOT NULL,
  bot_id TEXT,
  revision INTEGER NOT NULL,
  expires_at TEXT,
  expires_at_ms INTEGER,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL,
  PRIMARY KEY(user_id, scope_ref)
);
CREATE INDEX IF NOT EXISTS coordination_director_bot ON coordination_director(bot_id);
CREATE TABLE IF NOT EXISTS coordination_proposal(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  user_id TEXT NOT NULL,
  scope_ref TEXT NOT NULL,
  origin_ref TEXT NOT NULL,
  origin_kind TEXT NOT NULL,
  bot_id TEXT,
  config_version INTEGER,
  director_revision INTEGER,
  chat_id TEXT,
  task_id TEXT,
  reason TEXT NOT NULL,
  impact TEXT NOT NULL,
  uncertainty TEXT,
  evidence_refs TEXT NOT NULL,
  step_ids TEXT NOT NULL,
  as_of TEXT NOT NULL,
  as_of_ms INTEGER NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  state TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS coordination_prop_scope ON coordination_proposal(scope_ref, state);
CREATE TABLE IF NOT EXISTS coordination_step(
  id TEXT PRIMARY KEY,
  proposal_id TEXT NOT NULL,
  purpose TEXT NOT NULL,
  target_ref TEXT NOT NULL,
  input_refs TEXT NOT NULL,
  after_refs TEXT NOT NULL,
  return_scope_ref TEXT NOT NULL,
  limit_ref TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  pos INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS coordination_step_prop ON coordination_step(proposal_id, pos);
CREATE TABLE IF NOT EXISTS coordination_invitation(
  proposal_id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  not_before TEXT NOT NULL,
  not_before_ms INTEGER NOT NULL,
  muted INTEGER NOT NULL,
  last_prompt_proposal_revision INTEGER NOT NULL DEFAULT 0,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL,
  PRIMARY KEY(proposal_id, user_id)
);
CREATE TABLE IF NOT EXISTS coordination_impact_preview(
  impact_ref TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  bot_id TEXT,
  container_kind TEXT,
  container_id TEXT,
  revision INTEGER NOT NULL,
  fingerprint TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_request(
  request_id TEXT PRIMARY KEY,
  action TEXT NOT NULL,
  principal_key TEXT NOT NULL,
  params TEXT NOT NULL,
  result_json TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_event(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  event_id TEXT NOT NULL UNIQUE,
  kind TEXT NOT NULL,
  payload TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_return(
  step_id TEXT PRIMARY KEY,
  return_id TEXT NOT NULL UNIQUE,
  proposal_id TEXT NOT NULL,
  run_id TEXT NOT NULL,
  call_id TEXT NOT NULL,
  review_run_id TEXT NOT NULL,
  delivery_id TEXT NOT NULL,
  version TEXT NOT NULL,
  state TEXT NOT NULL,
  revision INTEGER NOT NULL,
  UNIQUE(run_id, call_id)
);
CREATE TABLE IF NOT EXISTS coordination_step_run(
  child_run_id TEXT PRIMARY KEY,
  proposal_id TEXT NOT NULL,
  step_id TEXT NOT NULL,
  parent_run_id TEXT,
  linked_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_memory_cache(
  memory_id TEXT PRIMARY KEY,
  content_ref TEXT NOT NULL,
  derived_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_page_cursor(
  token TEXT PRIMARY KEY,
  view TEXT NOT NULL,
  scope_ref TEXT NOT NULL,
  target_ref TEXT,
  watermark_seq INTEGER NOT NULL,
  last_ms INTEGER NOT NULL,
  last_key TEXT NOT NULL,
  expires_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_followup(
  trigger_ref TEXT PRIMARY KEY,
  delivery_id TEXT NOT NULL,
  version TEXT NOT NULL,
  proposal_id TEXT NOT NULL
);
"#;

pub fn apply(db: &Connection) -> Result<()> {
    db.execute_batch(DDL)?;
    Ok(())
}

pub fn bump_seq(db: &Connection) -> Result<i64> {
    db.execute(
        "INSERT INTO coordination_meta(key,value) VALUES('seq',1) \
         ON CONFLICT(key) DO UPDATE SET value=value+1",
        [],
    )?;
    Ok(db.query_row(
        "SELECT value FROM coordination_meta WHERE key='seq'",
        [],
        |r| r.get(0),
    )?)
}

pub fn current_seq(db: &Connection) -> Result<i64> {
    Ok(db
        .query_row(
            "SELECT value FROM coordination_meta WHERE key='seq'",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

pub fn next_id(db: &Connection, prefix: &str) -> Result<String> {
    let key = format!("id:{prefix}");
    db.execute(
        "INSERT INTO coordination_meta(key,value) VALUES(?1,1) \
         ON CONFLICT(key) DO UPDATE SET value=value+1",
        [&key],
    )?;
    let value: i64 = db.query_row(
        "SELECT value FROM coordination_meta WHERE key=?1",
        [&key],
        |r| r.get(0),
    )?;
    Ok(format!("{prefix}-{value:06}"))
}
