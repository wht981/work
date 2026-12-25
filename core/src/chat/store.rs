//! 同库 SQL 存储：幂等 DDL、id 分配、requestId 账本、事件、游标与行映射。
//! 全部表带 `chat_` 前缀；DDL 在 `Chat::new` 的事务内幂等执行，
//! 迁移合并归 #74（见 README）。
use super::{persist_err, ChatEventRow, ChatResult};
use handoff::api::chat::{Chat as ChatRecord, ChatTarget, Checkpoint, Draft, Message};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS chat_chats(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  title TEXT NOT NULL,
  state TEXT NOT NULL,
  target_revision INTEGER NOT NULL,
  target_id TEXT,
  location_id TEXT,
  source_chat_id TEXT,
  cutoff_message_id TEXT,
  cutoff_revision INTEGER,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_targets(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  route_id TEXT NOT NULL,
  options_id TEXT,
  bot_id TEXT,
  bot_config_version INTEGER,
  location_id TEXT
);
CREATE TABLE IF NOT EXISTS chat_messages(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  sequence INTEGER NOT NULL,
  source TEXT NOT NULL,
  author_id TEXT,
  source_run_id TEXT,
  source_ref TEXT,
  text TEXT,
  reference_ids TEXT NOT NULL,
  target_id TEXT,
  route_id TEXT,
  created_at TEXT NOT NULL,
  UNIQUE(chat_id, sequence)
);
CREATE TABLE IF NOT EXISTS chat_corrections(
  message_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  target_id TEXT NOT NULL,
  request_id TEXT NOT NULL,
  PRIMARY KEY(message_id, revision)
);
CREATE TABLE IF NOT EXISTS chat_drafts(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL UNIQUE,
  revision INTEGER NOT NULL,
  text TEXT NOT NULL,
  reference_ids TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_checkpoints(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  draft_id TEXT NOT NULL,
  draft_revision INTEGER NOT NULL,
  anchor INTEGER NOT NULL,
  focus INTEGER NOT NULL,
  scroll_top REAL NOT NULL,
  focus_area TEXT NOT NULL,
  material_id TEXT,
  material_version_id TEXT,
  position_id TEXT,
  text TEXT NOT NULL,
  reference_ids TEXT NOT NULL,
  saved_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_selection(
  chat_id TEXT PRIMARY KEY,
  selection INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_catalog(
  chat_id TEXT NOT NULL,
  selection INTEGER NOT NULL,
  route_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  revision INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  complete INTEGER NOT NULL,
  model_ids TEXT NOT NULL,
  PRIMARY KEY(chat_id, selection)
);
CREATE TABLE IF NOT EXISTS chat_requests(
  request_id TEXT PRIMARY KEY,
  principal TEXT NOT NULL,
  action TEXT NOT NULL,
  input TEXT NOT NULL,
  result TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_events(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  event_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  chat_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  detail TEXT,
  message_id TEXT,
  checkpoint_id TEXT,
  draft_id TEXT,
  draft_revision INTEGER
);
CREATE TABLE IF NOT EXISTS chat_fork_refs(
  chat_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  reference_id TEXT NOT NULL,
  PRIMARY KEY(chat_id, seq)
);
CREATE TABLE IF NOT EXISTS chat_cursors(
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  position TEXT NOT NULL,
  expires_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_attempts(
  request_id TEXT PRIMARY KEY,
  principal TEXT NOT NULL,
  message_id TEXT NOT NULL,
  chat_id TEXT NOT NULL,
  route_id TEXT NOT NULL,
  selection INTEGER NOT NULL,
  generation INTEGER NOT NULL,
  thread TEXT NOT NULL,
  frozen TEXT NOT NULL,
  state TEXT NOT NULL,
  revision INTEGER NOT NULL,
  writer INTEGER NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_receipts(
  source_id TEXT NOT NULL,
  evidence_id TEXT NOT NULL,
  request_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  revision INTEGER NOT NULL,
  PRIMARY KEY(source_id, evidence_id)
);
CREATE TABLE IF NOT EXISTS chat_queries(
  query_id TEXT PRIMARY KEY,
  request_id TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_impacts(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  digest TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_inbound_conflicts(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  chat_id TEXT NOT NULL,
  source_ref TEXT NOT NULL,
  existing_message_id TEXT NOT NULL,
  request_id TEXT NOT NULL,
  detail TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_tombstones(
  id TEXT PRIMARY KEY,
  deleted_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_ids(name TEXT PRIMARY KEY, value INTEGER NOT NULL);
";

/// 模块初始化：单事务内幂等建表。重复执行零变化。
pub(crate) fn init(db: &Connection) -> anyhow::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn next_id(db: &Connection, name: &str) -> ChatResult<String> {
    db.execute(
        "INSERT INTO chat_ids(name,value) VALUES(?1,1)
         ON CONFLICT(name) DO UPDATE SET value=value+1",
        [name],
    )
    .map_err(persist_err)?;
    let value: i64 = db
        .query_row("SELECT value FROM chat_ids WHERE name=?", [name], |r| {
            r.get(0)
        })
        .map_err(persist_err)?;
    Ok(format!("{name}-{value}"))
}

/// requestId 账本核对：同号同参重放原结果，同号异参冲突。
pub(crate) enum Dedup {
    Fresh,
    Replay(String),
}

pub(crate) fn dedup_check(
    tx: &Transaction<'_>,
    request_id: &str,
    principal: &str,
    action: &str,
    input: &str,
) -> ChatResult<Dedup> {
    let row: Option<(String, String, String, String)> = tx
        .query_row(
            "SELECT principal,action,input,result FROM chat_requests WHERE request_id=?",
            [request_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(persist_err)?;
    match row {
        None => Ok(Dedup::Fresh),
        Some((old_principal, old_action, old_input, result)) => {
            if old_principal == principal && old_action == action && old_input == input {
                Ok(Dedup::Replay(result))
            } else {
                // 跨主体/跨动作/异参一律冲突，且不返回原结果。
                Err(super::err(
                    handoff::api::code::REQUEST_MISMATCH,
                    format!("请求标识 {request_id} 已登记过不匹配的请求或无权披露。"),
                    Some(action.to_string()),
                    &["沿用原主体原标识与原内容", "换新标识另获批准"],
                ))
            }
        }
    }
}

pub(crate) fn dedup_record(
    tx: &Transaction<'_>,
    request_id: &str,
    principal: &str,
    action: &str,
    input: &str,
    result: &str,
) -> ChatResult<()> {
    tx.execute(
        "INSERT INTO chat_requests VALUES(?,?,?,?,?)",
        params![request_id, principal, action, input, result],
    )
    .map_err(persist_err)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn event(
    tx: &Transaction<'_>,
    kind: &str,
    chat_id: &str,
    revision: i64,
    detail: Option<&str>,
    message_id: Option<&str>,
    checkpoint_id: Option<&str>,
    draft_id: Option<&str>,
    draft_revision: Option<i64>,
) -> ChatResult<()> {
    let event_id = next_id(tx, "evt")?;
    tx.execute(
        "INSERT INTO chat_events(event_id,kind,chat_id,revision,detail,message_id,checkpoint_id,draft_id,draft_revision)
         VALUES(?,?,?,?,?,?,?,?,?)",
        params![
            event_id,
            kind,
            chat_id,
            revision,
            detail,
            message_id,
            checkpoint_id,
            draft_id,
            draft_revision
        ],
    )
    .map_err(persist_err)?;
    Ok(())
}

pub(crate) fn events_after(db: &Connection, after: i64) -> ChatResult<Vec<ChatEventRow>> {
    let mut stmt = db
        .prepare(
            "SELECT seq,event_id,kind,chat_id,revision,detail,message_id,checkpoint_id,draft_id,draft_revision
             FROM chat_events WHERE seq>? ORDER BY seq",
        )
        .map_err(persist_err)?;
    let rows = stmt
        .query_map([after], |r| {
            Ok(ChatEventRow {
                seq: r.get(0)?,
                event_id: r.get(1)?,
                kind: r.get(2)?,
                chat_id: r.get(3)?,
                revision: r.get(4)?,
                detail: r.get(5)?,
                message_id: r.get(6)?,
                checkpoint_id: r.get(7)?,
                draft_id: r.get(8)?,
                draft_revision: r.get(9)?,
            })
        })
        .map_err(persist_err)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(persist_err)?);
    }
    Ok(out)
}

fn parse_ids(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

pub(crate) fn row_to_chat(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChatRecord> {
    Ok(ChatRecord {
        id: r.get(0)?,
        revision: r.get(1)?,
        title: r.get(2)?,
        state: r.get(3)?,
        target_revision: r.get(4)?,
        target_id: r.get(5)?,
        location_id: r.get(6)?,
        source_chat_id: r.get(7)?,
        cutoff_message_id: r.get(8)?,
        cutoff_revision: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

pub(crate) const CHAT_COLS: &str =
    "id,revision,title,state,target_revision,target_id,location_id,source_chat_id,cutoff_message_id,cutoff_revision,updated_at";

pub(crate) fn get_chat(db: &Connection, id: &str) -> ChatResult<Option<ChatRecord>> {
    db.query_row(
        &format!("SELECT {CHAT_COLS} FROM chat_chats WHERE id=?"),
        [id],
        row_to_chat,
    )
    .optional()
    .map_err(persist_err)
}

pub(crate) fn row_to_target(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChatTarget> {
    Ok(ChatTarget {
        id: r.get(0)?,
        chat_id: r.get(1)?,
        route_id: r.get(2)?,
        options_id: r.get(3)?,
        bot_id: r.get(4)?,
        bot_config_version: r.get(5)?,
        location_id: r.get(6)?,
    })
}

pub(crate) const TARGET_COLS: &str =
    "id,chat_id,route_id,options_id,bot_id,bot_config_version,location_id";

pub(crate) fn get_target(db: &Connection, id: &str) -> ChatResult<Option<ChatTarget>> {
    db.query_row(
        &format!("SELECT {TARGET_COLS} FROM chat_targets WHERE id=?"),
        [id],
        row_to_target,
    )
    .optional()
    .map_err(persist_err)
}

pub(crate) fn row_to_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<Message> {
    let reference_ids: String = r.get(9)?;
    Ok(Message {
        id: r.get(0)?,
        chat_id: r.get(1)?,
        revision: r.get(2)?,
        sequence: r.get(3)?,
        source: r.get(4)?,
        author_id: r.get(5)?,
        source_run_id: r.get(6)?,
        source_ref: r.get(7)?,
        text: r.get(8)?,
        reference_ids: parse_ids(&reference_ids),
        target_id: r.get(10)?,
        route_id: r.get(11)?,
        created_at: r.get(12)?,
    })
}

pub(crate) const MESSAGE_COLS: &str =
    "id,chat_id,revision,sequence,source,author_id,source_run_id,source_ref,text,reference_ids,target_id,route_id,created_at";

pub(crate) fn get_message(db: &Connection, id: &str) -> ChatResult<Option<Message>> {
    db.query_row(
        &format!("SELECT {MESSAGE_COLS} FROM chat_messages WHERE id=?"),
        [id],
        row_to_message,
    )
    .optional()
    .map_err(persist_err)
}

pub(crate) fn get_draft_by_chat(db: &Connection, chat_id: &str) -> ChatResult<Option<Draft>> {
    db.query_row(
        "SELECT id,chat_id,revision,text,reference_ids FROM chat_drafts WHERE chat_id=?",
        [chat_id],
        |r| {
            let reference_ids: String = r.get(4)?;
            Ok(Draft {
                id: r.get(0)?,
                chat_id: r.get(1)?,
                revision: r.get(2)?,
                text: r.get(3)?,
                reference_ids: parse_ids(&reference_ids),
            })
        },
    )
    .optional()
    .map_err(persist_err)
}

/// 一条草稿修订（当前草稿或历史接续点）的正文与引用，用于 SaveMessage 核对
/// 「来自已保存稿」的原文。
pub(crate) fn draft_revision_content(
    db: &Connection,
    chat_id: &str,
    draft_revision: i64,
) -> ChatResult<Option<(String, Vec<String>)>> {
    if let Some(draft) = get_draft_by_chat(db, chat_id)? {
        if draft.revision == draft_revision {
            return Ok(Some((draft.text, draft.reference_ids)));
        }
    }
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT text,reference_ids FROM chat_checkpoints WHERE chat_id=? AND draft_revision=?",
            params![chat_id, draft_revision],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(persist_err)?;
    Ok(row.map(|(text, ids)| (text, parse_ids(&ids))))
}

pub(crate) fn row_to_checkpoint(r: &rusqlite::Row<'_>) -> rusqlite::Result<Checkpoint> {
    Ok(Checkpoint {
        id: r.get(0)?,
        chat_id: r.get(1)?,
        draft_id: r.get(2)?,
        draft_revision: r.get(3)?,
        anchor: r.get(4)?,
        focus: r.get(5)?,
        scroll_top: r.get(6)?,
        focus_area: r.get(7)?,
        material_id: r.get(8)?,
        material_version_id: r.get(9)?,
        position_id: r.get(10)?,
        saved_at: r.get(11)?,
    })
}

pub(crate) const CHECKPOINT_COLS: &str =
    "id,chat_id,draft_id,draft_revision,anchor,focus,scroll_top,focus_area,material_id,material_version_id,position_id,saved_at";

pub(crate) fn get_checkpoint(db: &Connection, id: &str) -> ChatResult<Option<Checkpoint>> {
    db.query_row(
        &format!("SELECT {CHECKPOINT_COLS} FROM chat_checkpoints WHERE id=?"),
        [id],
        row_to_checkpoint,
    )
    .optional()
    .map_err(persist_err)
}

pub(crate) fn selection(db: &Connection, chat_id: &str) -> ChatResult<i64> {
    Ok(db
        .query_row(
            "SELECT selection FROM chat_selection WHERE chat_id=?",
            [chat_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(persist_err)?
        .unwrap_or(0))
}
