//! SQLite persistence for coordination on the caller's Core connection.
//! Idempotent DDL only; never bumps `PRAGMA user_version` and never touches
//! `core/migrations/` (folded into numbered migrations by #74).

use anyhow::Result;
use handoff::api::coordination::{
    Bot, BotConfig, BotMemory, CoordinationProposal, CoordinationStep, Director,
    DirectorInvitation, Participation, Team,
};
use rusqlite::{params, Connection, OptionalExtension};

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

#[derive(Clone, Debug)]
pub struct TeamRow {
    pub team: Team,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn team_from_row(r: &rusqlite::Row) -> rusqlite::Result<TeamRow> {
    Ok(TeamRow {
        team: Team {
            id: r.get(0)?,
            name: r.get(1)?,
            owner_id: r.get(2)?,
            revision: r.get(3)?,
        },
        updated_ms: r.get(4)?,
        updated_seq: r.get(5)?,
    })
}

pub fn team(db: &Connection, id: &str) -> Result<Option<TeamRow>> {
    Ok(db
        .query_row(
            "SELECT id,name,owner_id,revision,updated_ms,updated_seq FROM coordination_team WHERE id=?1",
            [id],
            team_from_row,
        )
        .optional()?)
}

pub fn teams_all(db: &Connection) -> Result<Vec<TeamRow>> {
    let mut st = db.prepare(
        "SELECT id,name,owner_id,revision,updated_ms,updated_seq FROM coordination_team",
    )?;
    let mapped = st.query_map([], team_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn team_insert(db: &Connection, row: &TeamRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_team(id,name,owner_id,revision,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            row.team.id,
            row.team.name,
            row.team.owner_id,
            row.team.revision,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn team_update(db: &Connection, row: &TeamRow, updated_at: &str) -> Result<()> {
    db.execute(
        "UPDATE coordination_team SET name=?2,revision=?3,updated_at=?4,updated_ms=?5,updated_seq=?6 WHERE id=?1",
        params![
            row.team.id,
            row.team.name,
            row.team.revision,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct BotRow {
    pub bot: Bot,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn bot_from_row(r: &rusqlite::Row) -> rusqlite::Result<BotRow> {
    Ok(BotRow {
        bot: Bot {
            id: r.get(0)?,
            owner_id: r.get(1)?,
            name: r.get(2)?,
            revision: r.get(3)?,
            config_version: r.get(4)?,
            state: r.get(5)?,
        },
        updated_ms: r.get(6)?,
        updated_seq: r.get(7)?,
    })
}

pub fn bot(db: &Connection, id: &str) -> Result<Option<BotRow>> {
    Ok(db
        .query_row(
            "SELECT id,owner_id,name,revision,config_version,state,updated_ms,updated_seq \
             FROM coordination_bot WHERE id=?1",
            [id],
            bot_from_row,
        )
        .optional()?)
}

pub fn bots_all(db: &Connection) -> Result<Vec<BotRow>> {
    let mut st = db.prepare(
        "SELECT id,owner_id,name,revision,config_version,state,updated_ms,updated_seq FROM coordination_bot",
    )?;
    let mapped = st.query_map([], bot_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn bot_insert(db: &Connection, row: &BotRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_bot(id,owner_id,name,revision,config_version,state,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            row.bot.id,
            row.bot.owner_id,
            row.bot.name,
            row.bot.revision,
            row.bot.config_version,
            row.bot.state,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn bot_update(db: &Connection, row: &BotRow, updated_at: &str) -> Result<()> {
    db.execute(
        "UPDATE coordination_bot SET name=?2,revision=?3,config_version=?4,state=?5,updated_at=?6,updated_ms=?7,updated_seq=?8 WHERE id=?1",
        params![
            row.bot.id,
            row.bot.name,
            row.bot.revision,
            row.bot.config_version,
            row.bot.state,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn config_insert(db: &Connection, cfg: &BotConfig, created_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_bot_config(bot_id,version,duty,skill_refs,tools,harness_id,model_ref,created_at) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            cfg.bot_id,
            cfg.version,
            cfg.duty,
            serde_json::to_string(&cfg.skill_refs)?,
            serde_json::to_string(&cfg.tools)?,
            cfg.harness_id,
            cfg.model_ref,
            created_at
        ],
    )?;
    Ok(())
}

fn config_from_row(r: &rusqlite::Row) -> rusqlite::Result<(BotConfig, String)> {
    let skills: String = r.get(3)?;
    let tools: String = r.get(4)?;
    Ok((
        BotConfig {
            bot_id: r.get(0)?,
            version: r.get(1)?,
            duty: r.get(2)?,
            skill_refs: serde_json::from_str(&skills).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            tools: serde_json::from_str(&tools).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            harness_id: r.get(5)?,
            model_ref: r.get(6)?,
        },
        r.get(7)?,
    ))
}

pub fn config(db: &Connection, bot_id: &str, version: i64) -> Result<Option<BotConfig>> {
    Ok(db
        .query_row(
            "SELECT bot_id,version,duty,skill_refs,tools,harness_id,model_ref,created_at \
             FROM coordination_bot_config WHERE bot_id=?1 AND version=?2",
            params![bot_id, version],
            config_from_row,
        )
        .optional()?
        .map(|(c, _)| c))
}

pub fn config_history(db: &Connection, bot_id: &str) -> Result<Vec<BotConfig>> {
    let mut st = db.prepare(
        "SELECT bot_id,version,duty,skill_refs,tools,harness_id,model_ref,created_at \
         FROM coordination_bot_config WHERE bot_id=?1 ORDER BY version ASC",
    )?;
    let mapped = st.query_map([bot_id], config_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().map(|(c, _)| c).collect())
}

#[derive(Clone, Debug)]
pub struct PartRow {
    pub part: Participation,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn part_from_row(r: &rusqlite::Row) -> rusqlite::Result<PartRow> {
    Ok(PartRow {
        part: Participation {
            subject_kind: r.get(0)?,
            subject_id: r.get(1)?,
            container_kind: r.get(2)?,
            container_id: r.get(3)?,
            present: r.get::<_, i64>(4)? != 0,
            revision: r.get(5)?,
        },
        updated_ms: r.get(6)?,
        updated_seq: r.get(7)?,
    })
}

const PART_COLS: &str =
    "subject_kind,subject_id,container_kind,container_id,present,revision,updated_ms,updated_seq";

pub fn participation(
    db: &Connection,
    sk: &str,
    sid: &str,
    ck: &str,
    cid: &str,
) -> Result<Option<PartRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {PART_COLS} FROM coordination_participation \
                 WHERE subject_kind=?1 AND subject_id=?2 AND container_kind=?3 AND container_id=?4"
            ),
            params![sk, sid, ck, cid],
            part_from_row,
        )
        .optional()?)
}

pub fn participations_all(db: &Connection) -> Result<Vec<PartRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {PART_COLS} FROM coordination_participation"
    ))?;
    let mapped = st.query_map([], part_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn participations_for_container(db: &Connection, ck: &str, cid: &str) -> Result<Vec<PartRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {PART_COLS} FROM coordination_participation WHERE container_kind=?1 AND container_id=?2"
    ))?;
    let mapped = st.query_map(params![ck, cid], part_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn participations_for_subject_bot(db: &Connection, bot_id: &str) -> Result<Vec<PartRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {PART_COLS} FROM coordination_participation WHERE subject_kind='Bot' AND subject_id=?1"
    ))?;
    let mapped = st.query_map([bot_id], part_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn participation_upsert(db: &Connection, row: &PartRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_participation(subject_kind,subject_id,container_kind,container_id,present,revision,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) \
         ON CONFLICT(subject_kind,subject_id,container_kind,container_id) DO UPDATE SET \
         present=excluded.present,revision=excluded.revision,updated_at=excluded.updated_at,updated_ms=excluded.updated_ms,updated_seq=excluded.updated_seq",
        params![
            row.part.subject_kind,
            row.part.subject_id,
            row.part.container_kind,
            row.part.container_id,
            i64::from(row.part.present),
            row.part.revision,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct MemRow {
    pub mem: BotMemory,
    pub expires_ms: i64,
    pub deleted: bool,
    pub source_revoked: bool,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn mem_from_row(r: &rusqlite::Row) -> rusqlite::Result<MemRow> {
    Ok(MemRow {
        mem: BotMemory {
            id: r.get(0)?,
            bot_id: r.get(1)?,
            source_ref: r.get(2)?,
            scope_ref: r.get(3)?,
            content_ref: r.get(4)?,
            expires_at: r.get(5)?,
            revision: r.get(6)?,
        },
        expires_ms: r.get(7)?,
        deleted: r.get::<_, i64>(8)? != 0,
        source_revoked: r.get::<_, i64>(9)? != 0,
        updated_ms: r.get(10)?,
        updated_seq: r.get(11)?,
    })
}

const MEM_COLS: &str = "id,bot_id,source_ref,scope_ref,content_ref,expires_at,revision,expires_at_ms,deleted,source_revoked,updated_ms,updated_seq";

pub fn memory(db: &Connection, id: &str) -> Result<Option<MemRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {MEM_COLS} FROM coordination_memory WHERE id=?1"),
            [id],
            mem_from_row,
        )
        .optional()?)
}

pub fn memories_all(db: &Connection) -> Result<Vec<MemRow>> {
    let mut st = db.prepare(&format!("SELECT {MEM_COLS} FROM coordination_memory"))?;
    let mapped = st.query_map([], mem_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn memories_for_bot(db: &Connection, bot_id: &str) -> Result<Vec<MemRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {MEM_COLS} FROM coordination_memory WHERE bot_id=?1"
    ))?;
    let mapped = st.query_map([bot_id], mem_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn memory_insert(db: &Connection, row: &MemRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_memory(id,bot_id,source_ref,scope_ref,content_ref,expires_at,expires_at_ms,revision,deleted,source_revoked,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        params![
            row.mem.id,
            row.mem.bot_id,
            row.mem.source_ref,
            row.mem.scope_ref,
            row.mem.content_ref,
            row.mem.expires_at,
            row.expires_ms,
            row.mem.revision,
            i64::from(row.deleted),
            i64::from(row.source_revoked),
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn memory_update(db: &Connection, row: &MemRow, updated_at: &str) -> Result<()> {
    db.execute(
        "UPDATE coordination_memory SET source_ref=?2,scope_ref=?3,content_ref=?4,expires_at=?5,expires_at_ms=?6,revision=?7,deleted=?8,source_revoked=?9,updated_at=?10,updated_ms=?11,updated_seq=?12 WHERE id=?1",
        params![
            row.mem.id,
            row.mem.source_ref,
            row.mem.scope_ref,
            row.mem.content_ref,
            row.mem.expires_at,
            row.expires_ms,
            row.mem.revision,
            i64::from(row.deleted),
            i64::from(row.source_revoked),
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn cache_clear_for_bot(db: &Connection, bot_id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM coordination_memory_cache WHERE memory_id IN (SELECT id FROM coordination_memory WHERE bot_id=?1)",
        [bot_id],
    )?;
    Ok(())
}

pub fn cache_clear(db: &Connection, memory_id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM coordination_memory_cache WHERE memory_id=?1",
        [memory_id],
    )?;
    Ok(())
}

pub fn cache_put(
    db: &Connection,
    memory_id: &str,
    content_ref: &str,
    derived_at: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_memory_cache(memory_id,content_ref,derived_at) VALUES(?1,?2,?3) \
         ON CONFLICT(memory_id) DO UPDATE SET content_ref=excluded.content_ref,derived_at=excluded.derived_at",
        params![memory_id, content_ref, derived_at],
    )?;
    Ok(())
}

pub fn cache_count(db: &Connection, bot_id: Option<&str>) -> Result<i64> {
    match bot_id {
        Some(b) => Ok(db.query_row(
            "SELECT COUNT(*) FROM coordination_memory_cache WHERE memory_id IN (SELECT id FROM coordination_memory WHERE bot_id=?1)",
            [b],
            |r| r.get(0),
        )?),
        None => Ok(db.query_row("SELECT COUNT(*) FROM coordination_memory_cache", [], |r| {
            r.get(0)
        })?),
    }
}

#[derive(Clone, Debug)]
pub struct DirRow {
    pub dir: Director,
    pub expires_ms: Option<i64>,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn dir_from_row(r: &rusqlite::Row) -> rusqlite::Result<DirRow> {
    Ok(DirRow {
        dir: Director {
            user_id: r.get(0)?,
            scope_ref: r.get(1)?,
            bot_id: r.get(2)?,
            revision: r.get(3)?,
            expires_at: r.get(4)?,
        },
        expires_ms: r.get(5)?,
        updated_ms: r.get(6)?,
        updated_seq: r.get(7)?,
    })
}

const DIR_COLS: &str =
    "user_id,scope_ref,bot_id,revision,expires_at,expires_at_ms,updated_ms,updated_seq";

pub fn director(db: &Connection, user_id: &str, scope_ref: &str) -> Result<Option<DirRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {DIR_COLS} FROM coordination_director WHERE user_id=?1 AND scope_ref=?2"
            ),
            params![user_id, scope_ref],
            dir_from_row,
        )
        .optional()?)
}

pub fn directors_all(db: &Connection) -> Result<Vec<DirRow>> {
    let mut st = db.prepare(&format!("SELECT {DIR_COLS} FROM coordination_director"))?;
    let mapped = st.query_map([], dir_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn directors_for_bot(db: &Connection, bot_id: &str) -> Result<Vec<DirRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {DIR_COLS} FROM coordination_director WHERE bot_id=?1"
    ))?;
    let mapped = st.query_map([bot_id], dir_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn director_upsert(db: &Connection, row: &DirRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_director(user_id,scope_ref,bot_id,revision,expires_at,expires_at_ms,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) \
         ON CONFLICT(user_id,scope_ref) DO UPDATE SET bot_id=excluded.bot_id,revision=excluded.revision,expires_at=excluded.expires_at,expires_at_ms=excluded.expires_at_ms,updated_at=excluded.updated_at,updated_ms=excluded.updated_ms,updated_seq=excluded.updated_seq",
        params![
            row.dir.user_id,
            row.dir.scope_ref,
            row.dir.bot_id,
            row.dir.revision,
            row.dir.expires_at,
            row.expires_ms,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct PropRow {
    pub prop: CoordinationProposal,
    pub as_of_ms: i64,
    pub expires_ms: i64,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn json_col<T: serde::de::DeserializeOwned>(s: &str, col: usize) -> rusqlite::Result<T> {
    serde_json::from_str(s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn prop_from_row(r: &rusqlite::Row) -> rusqlite::Result<PropRow> {
    let ev: String = r.get(14)?;
    let steps: String = r.get(15)?;
    Ok(PropRow {
        prop: CoordinationProposal {
            id: r.get(0)?,
            revision: r.get(1)?,
            user_id: r.get(2)?,
            scope_ref: r.get(3)?,
            origin_ref: r.get(4)?,
            origin_kind: r.get(5)?,
            bot_id: r.get(6)?,
            config_version: r.get(7)?,
            director_revision: r.get(8)?,
            chat_id: r.get(9)?,
            task_id: r.get(10)?,
            reason: r.get(11)?,
            impact: r.get(12)?,
            uncertainty: r.get(13)?,
            evidence_refs: json_col(&ev, 14)?,
            step_ids: json_col(&steps, 15)?,
            as_of: r.get(16)?,
            expires_at: r.get(18)?,
            state: r.get(20)?,
        },
        as_of_ms: r.get(17)?,
        expires_ms: r.get(19)?,
        updated_ms: r.get(21)?,
        updated_seq: r.get(22)?,
    })
}

const PROP_COLS: &str = "id,revision,user_id,scope_ref,origin_ref,origin_kind,bot_id,config_version,director_revision,chat_id,task_id,reason,impact,uncertainty,evidence_refs,step_ids,as_of,as_of_ms,expires_at,expires_at_ms,state,updated_ms,updated_seq";

pub fn proposal(db: &Connection, id: &str) -> Result<Option<PropRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {PROP_COLS} FROM coordination_proposal WHERE id=?1"),
            [id],
            prop_from_row,
        )
        .optional()?)
}

pub fn proposals_all(db: &Connection) -> Result<Vec<PropRow>> {
    let mut st = db.prepare(&format!("SELECT {PROP_COLS} FROM coordination_proposal"))?;
    let mapped = st.query_map([], prop_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn proposal_insert(db: &Connection, row: &PropRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_proposal(id,revision,user_id,scope_ref,origin_ref,origin_kind,bot_id,config_version,director_revision,chat_id,task_id,reason,impact,uncertainty,evidence_refs,step_ids,as_of,as_of_ms,expires_at,expires_at_ms,state,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)",
        params![
            row.prop.id,
            row.prop.revision,
            row.prop.user_id,
            row.prop.scope_ref,
            row.prop.origin_ref,
            row.prop.origin_kind,
            row.prop.bot_id,
            row.prop.config_version,
            row.prop.director_revision,
            row.prop.chat_id,
            row.prop.task_id,
            row.prop.reason,
            row.prop.impact,
            row.prop.uncertainty,
            serde_json::to_string(&row.prop.evidence_refs)?,
            serde_json::to_string(&row.prop.step_ids)?,
            row.prop.as_of,
            row.as_of_ms,
            row.prop.expires_at,
            row.expires_ms,
            row.prop.state,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn proposal_update_state(
    db: &Connection,
    id: &str,
    state: &str,
    revision: i64,
    now_ms: i64,
    now_seq: i64,
    now_iso: &str,
) -> Result<()> {
    db.execute(
        "UPDATE coordination_proposal SET state=?2,revision=?3,updated_ms=?4,updated_seq=?5,updated_at=?6 WHERE id=?1",
        params![id, state, revision, now_ms, now_seq, now_iso],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct StepRow {
    pub step: CoordinationStep,
    pub expires_ms: i64,
    pub pos: i64,
}

fn step_from_row(r: &rusqlite::Row) -> rusqlite::Result<StepRow> {
    let inputs: String = r.get(4)?;
    let after: String = r.get(5)?;
    Ok(StepRow {
        step: CoordinationStep {
            id: r.get(0)?,
            proposal_id: r.get(1)?,
            purpose: r.get(2)?,
            target_ref: r.get(3)?,
            input_refs: json_col(&inputs, 4)?,
            after: json_col(&after, 5)?,
            return_scope_ref: r.get(6)?,
            limit_ref: r.get(7)?,
            expires_at: r.get(8)?,
        },
        expires_ms: r.get(9)?,
        pos: r.get(10)?,
    })
}

const STEP_COLS: &str =
    "id,proposal_id,purpose,target_ref,input_refs,after_refs,return_scope_ref,limit_ref,expires_at,expires_at_ms,pos";

pub fn step(db: &Connection, id: &str) -> Result<Option<StepRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {STEP_COLS} FROM coordination_step WHERE id=?1"),
            [id],
            step_from_row,
        )
        .optional()?)
}

pub fn steps_for_proposal(db: &Connection, proposal_id: &str) -> Result<Vec<StepRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {STEP_COLS} FROM coordination_step WHERE proposal_id=?1 ORDER BY pos ASC"
    ))?;
    let mapped = st.query_map([proposal_id], step_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn step_insert(db: &Connection, row: &StepRow) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_step(id,proposal_id,purpose,target_ref,input_refs,after_refs,return_scope_ref,limit_ref,expires_at,expires_at_ms,pos) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            row.step.id,
            row.step.proposal_id,
            row.step.purpose,
            row.step.target_ref,
            serde_json::to_string(&row.step.input_refs)?,
            serde_json::to_string(&row.step.after)?,
            row.step.return_scope_ref,
            row.step.limit_ref,
            row.step.expires_at,
            row.expires_ms,
            row.pos
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct InvRow {
    pub inv: DirectorInvitation,
    pub not_before_ms: i64,
    pub last_prompt_prop_rev: i64,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn inv_from_row(r: &rusqlite::Row) -> rusqlite::Result<InvRow> {
    Ok(InvRow {
        inv: DirectorInvitation {
            proposal_id: r.get(0)?,
            user_id: r.get(1)?,
            revision: r.get(2)?,
            not_before: r.get(3)?,
            muted: r.get::<_, i64>(5)? != 0,
        },
        not_before_ms: r.get(4)?,
        last_prompt_prop_rev: r.get(6)?,
        updated_ms: r.get(7)?,
        updated_seq: r.get(8)?,
    })
}

pub fn invitation(db: &Connection, proposal_id: &str, user_id: &str) -> Result<Option<InvRow>> {
    Ok(db
        .query_row(
            "SELECT proposal_id,user_id,revision,not_before,not_before_ms,muted,last_prompt_proposal_revision,updated_ms,updated_seq \
             FROM coordination_invitation WHERE proposal_id=?1 AND user_id=?2",
            params![proposal_id, user_id],
            inv_from_row,
        )
        .optional()?)
}

pub fn invitations_all(db: &Connection) -> Result<Vec<InvRow>> {
    let mut st = db.prepare(
        "SELECT proposal_id,user_id,revision,not_before,not_before_ms,muted,last_prompt_proposal_revision,updated_ms,updated_seq FROM coordination_invitation",
    )?;
    let mapped = st.query_map([], inv_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn invitation_upsert(
    db: &Connection,
    row: &InvRow,
    updated_at: &str,
    last_prompt_prop_rev: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_invitation(proposal_id,user_id,revision,not_before,not_before_ms,muted,last_prompt_proposal_revision,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) \
         ON CONFLICT(proposal_id,user_id) DO UPDATE SET revision=excluded.revision,not_before=excluded.not_before,not_before_ms=excluded.not_before_ms,muted=excluded.muted,last_prompt_proposal_revision=excluded.last_prompt_proposal_revision,updated_at=excluded.updated_at,updated_ms=excluded.updated_ms,updated_seq=excluded.updated_seq",
        params![
            row.inv.proposal_id,
            row.inv.user_id,
            row.inv.revision,
            row.inv.not_before,
            row.not_before_ms,
            i64::from(row.inv.muted),
            last_prompt_prop_rev,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct ImpactPreviewRow {
    pub impact_ref: String,
    pub kind: String,
    pub bot_id: Option<String>,
    pub container_kind: Option<String>,
    pub container_id: Option<String>,
    pub revision: i64,
    pub fingerprint: String,
    pub expires_at: String,
    pub expires_ms: i64,
}

pub fn impact_insert(db: &Connection, row: &ImpactPreviewRow, created_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_impact_preview(impact_ref,kind,bot_id,container_kind,container_id,revision,fingerprint,expires_at,expires_at_ms,created_at) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            row.impact_ref,
            row.kind,
            row.bot_id,
            row.container_kind,
            row.container_id,
            row.revision,
            row.fingerprint,
            row.expires_at,
            row.expires_ms,
            created_at
        ],
    )?;
    Ok(())
}

pub fn impact_get(db: &Connection, impact_ref: &str) -> Result<Option<ImpactPreviewRow>> {
    Ok(db
        .query_row(
            "SELECT impact_ref,kind,bot_id,container_kind,container_id,revision,fingerprint,expires_at,expires_at_ms FROM coordination_impact_preview WHERE impact_ref=?1",
            [impact_ref],
            |r| {
                Ok(ImpactPreviewRow {
                    impact_ref: r.get(0)?,
                    kind: r.get(1)?,
                    bot_id: r.get(2)?,
                    container_kind: r.get(3)?,
                    container_id: r.get(4)?,
                    revision: r.get(5)?,
                    fingerprint: r.get(6)?,
                    expires_at: r.get(7)?,
                    expires_ms: r.get(8)?,
                })
            },
        )
        .optional()?)
}

pub fn impact_delete_for_bot(db: &Connection, bot_id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM coordination_impact_preview WHERE bot_id=?1",
        [bot_id],
    )?;
    Ok(())
}

pub struct RequestRow {
    pub action: String,
    pub principal_key: String,
    pub params: String,
    pub result_json: String,
}

pub fn request(db: &Connection, request_id: &str) -> Result<Option<RequestRow>> {
    Ok(db
        .query_row(
            "SELECT action,principal_key,params,result_json FROM coordination_request WHERE request_id=?1",
            [request_id],
            |r| {
                Ok(RequestRow {
                    action: r.get(0)?,
                    principal_key: r.get(1)?,
                    params: r.get(2)?,
                    result_json: r.get(3)?,
                })
            },
        )
        .optional()?)
}

pub fn request_insert(
    db: &Connection,
    request_id: &str,
    row: &RequestRow,
    created_at: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_request(request_id,action,principal_key,params,result_json,created_at) \
         VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            request_id,
            row.action,
            row.principal_key,
            row.params,
            row.result_json,
            created_at
        ],
    )?;
    Ok(())
}

pub fn event_insert(
    db: &Connection,
    event_id: &str,
    kind: &str,
    payload: &str,
    at: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_event(event_id,kind,payload,created_at) VALUES(?1,?2,?3,?4)",
        params![event_id, kind, payload, at],
    )?;
    Ok(())
}

pub fn event_rows(db: &Connection) -> Result<Vec<(i64, String, String)>> {
    let mut st = db.prepare("SELECT seq,kind,payload FROM coordination_event ORDER BY seq ASC")?;
    let mapped = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub struct ReturnRow {
    pub step_id: String,
    pub return_id: String,
    pub proposal_id: String,
    pub run_id: String,
    pub call_id: String,
    pub review_run_id: String,
    pub delivery_id: String,
    pub version: String,
    pub state: String,
    pub revision: i64,
}

pub fn return_by_step(db: &Connection, step_id: &str) -> Result<Option<ReturnRow>> {
    Ok(db
        .query_row(
            "SELECT step_id,return_id,proposal_id,run_id,call_id,review_run_id,delivery_id,version,state,revision FROM coordination_return WHERE step_id=?1",
            [step_id],
            return_from_row,
        )
        .optional()?)
}

pub fn return_by_id(db: &Connection, return_id: &str) -> Result<Option<ReturnRow>> {
    Ok(db
        .query_row(
            "SELECT step_id,return_id,proposal_id,run_id,call_id,review_run_id,delivery_id,version,state,revision FROM coordination_return WHERE return_id=?1",
            [return_id],
            return_from_row,
        )
        .optional()?)
}

pub fn return_by_call(db: &Connection, run_id: &str, call_id: &str) -> Result<Option<ReturnRow>> {
    Ok(db
        .query_row(
            "SELECT step_id,return_id,proposal_id,run_id,call_id,review_run_id,delivery_id,version,state,revision FROM coordination_return WHERE run_id=?1 AND call_id=?2",
            params![run_id, call_id],
            return_from_row,
        )
        .optional()?)
}

fn return_from_row(r: &rusqlite::Row) -> rusqlite::Result<ReturnRow> {
    Ok(ReturnRow {
        step_id: r.get(0)?,
        return_id: r.get(1)?,
        proposal_id: r.get(2)?,
        run_id: r.get(3)?,
        call_id: r.get(4)?,
        review_run_id: r.get(5)?,
        delivery_id: r.get(6)?,
        version: r.get(7)?,
        state: r.get(8)?,
        revision: r.get(9)?,
    })
}

pub fn return_insert(db: &Connection, row: &ReturnRow) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_return(step_id,return_id,proposal_id,run_id,call_id,review_run_id,delivery_id,version,state,revision) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            row.step_id,
            row.return_id,
            row.proposal_id,
            row.run_id,
            row.call_id,
            row.review_run_id,
            row.delivery_id,
            row.version,
            row.state,
            row.revision
        ],
    )?;
    Ok(())
}

pub fn return_update_state(
    db: &Connection,
    return_id: &str,
    state: &str,
    revision: i64,
) -> Result<()> {
    db.execute(
        "UPDATE coordination_return SET state=?2,revision=?3 WHERE return_id=?1",
        params![return_id, state, revision],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct StepRunRow {
    pub child_run_id: String,
    pub proposal_id: String,
    pub step_id: String,
    pub parent_run_id: Option<String>,
}

pub fn step_run(db: &Connection, child_run_id: &str) -> Result<Option<StepRunRow>> {
    Ok(db
        .query_row(
            "SELECT child_run_id,proposal_id,step_id,parent_run_id FROM coordination_step_run WHERE child_run_id=?1",
            [child_run_id],
            |r| {
                Ok(StepRunRow {
                    child_run_id: r.get(0)?,
                    proposal_id: r.get(1)?,
                    step_id: r.get(2)?,
                    parent_run_id: r.get(3)?,
                })
            },
        )
        .optional()?)
}

pub fn step_run_insert(db: &Connection, row: &StepRunRow, at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_step_run(child_run_id,proposal_id,step_id,parent_run_id,linked_at) VALUES(?1,?2,?3,?4,?5)",
        params![row.child_run_id, row.proposal_id, row.step_id, row.parent_run_id, at],
    )?;
    Ok(())
}

pub fn followup(db: &Connection, trigger_ref: &str) -> Result<Option<(String, String, String)>> {
    Ok(db
        .query_row(
            "SELECT delivery_id,version,proposal_id FROM coordination_followup WHERE trigger_ref=?1",
            [trigger_ref],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
}

pub fn followup_insert(
    db: &Connection,
    trigger_ref: &str,
    delivery_id: &str,
    version: &str,
    proposal_id: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_followup(trigger_ref,delivery_id,version,proposal_id) VALUES(?1,?2,?3,?4)",
        params![trigger_ref, delivery_id, version, proposal_id],
    )?;
    Ok(())
}

pub fn mark_source_revoked(db: &Connection, source_ref: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_meta(key,value) VALUES(?1,1) ON CONFLICT(key) DO UPDATE SET value=1",
        [format!("revoked-source:{source_ref}")],
    )?;
    Ok(())
}

pub fn is_source_revoked(db: &Connection, source_ref: &str) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT value FROM coordination_meta WHERE key=?1",
            [format!("revoked-source:{source_ref}")],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or(0)
        == 1)
}

pub struct CursorRow {
    pub view: String,
    pub scope_ref: String,
    pub target_ref: Option<String>,
    pub watermark_seq: i64,
    pub last_ms: i64,
    pub last_key: String,
    pub expires_ms: i64,
}

pub fn cursor_insert(db: &Connection, row: &CursorRow) -> Result<String> {
    let token: String = db.query_row("SELECT hex(randomblob(16))", [], |r| r.get(0))?;
    let full = format!("pc1-{token}");
    db.execute(
        "INSERT INTO coordination_page_cursor(token,view,scope_ref,target_ref,watermark_seq,last_ms,last_key,expires_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![full, row.view, row.scope_ref, row.target_ref, row.watermark_seq, row.last_ms, row.last_key, row.expires_ms],
    )?;
    Ok(full)
}

pub fn cursor_prune_expired(db: &Connection, now_ms: i64) -> Result<()> {
    db.execute(
        "DELETE FROM coordination_page_cursor WHERE expires_ms <= ?1",
        [now_ms],
    )?;
    Ok(())
}

pub fn cursor_get(db: &Connection, token: &str) -> Result<Option<CursorRow>> {
    Ok(db
        .query_row(
            "SELECT view,scope_ref,target_ref,watermark_seq,last_ms,last_key,expires_ms FROM coordination_page_cursor WHERE token=?1",
            [token],
            |r| {
                Ok(CursorRow {
                    view: r.get(0)?,
                    scope_ref: r.get(1)?,
                    target_ref: r.get(2)?,
                    watermark_seq: r.get(3)?,
                    last_ms: r.get(4)?,
                    last_key: r.get(5)?,
                    expires_ms: r.get(6)?,
                })
            },
        )
        .optional()?)
}
