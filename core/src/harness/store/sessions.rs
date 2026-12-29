use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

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

impl SessionRow {
    pub(in crate::harness) fn verified_key(
        &self,
        env: &super::registry::EnvRow,
    ) -> Option<crate::harness::NativeKey> {
        let raw = self.native_key.as_deref()?;
        let [source_id, account_id, profile_id, native_thread] =
            serde_json::from_str::<[String; 4]>(raw).ok()?;
        if self.harness_id != env.id
            || source_id != env.source_id
            || account_id != env.account_id
            || profile_id != env.profile_id
            || native_thread.trim().is_empty()
        {
            return None;
        }
        let key = crate::harness::NativeKey {
            source_id,
            account_id,
            profile_id,
            native_thread,
        };
        (key.encode() == raw).then_some(key)
    }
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

/// A SessionBound event identifies a Run and a Session but not its intent.
/// Match the immutable origin and cutoff on both sides. Two new intents
/// or two identical forks in one Run cannot be told apart by their order.
pub fn bound_session_id(db: &Connection, intent: &IntentRow) -> Result<Option<String>> {
    let Some(run) = intent.run_id.as_deref().filter(|id| !id.trim().is_empty()) else {
        return Ok(None);
    };
    let owners: i64 = db.query_row(
        "SELECT count(*) FROM harness_intent
         WHERE state='bound' AND chat_id=? AND harness_id=? AND run_id=?
         AND source_session_id IS ? AND cutoff_id IS ?",
        params![
            intent.chat_id,
            intent.harness_id,
            run,
            intent.source_session_id,
            intent.cutoff_id
        ],
        |r| r.get(0),
    )?;
    if owners != 1 {
        return Ok(None);
    }
    let mut stmt = db.prepare(
        "SELECT e.event_id,e.revision,e.payload,s.id FROM harness_event e
         LEFT JOIN harness_session s ON json_extract(e.payload,'$.sessionId')=s.id
         WHERE e.kind='SessionBound' AND json_extract(e.payload,'$.chatId')=?
         AND json_extract(e.payload,'$.harnessId')=? AND json_extract(e.payload,'$.runId')=?
         AND (s.id IS NULL OR (s.source_session_id IS ? AND s.cutoff_id IS ?)) LIMIT 2",
    )?;
    let mut rows = stmt.query(params![
        intent.chat_id,
        intent.harness_id,
        run,
        intent.source_session_id,
        intent.cutoff_id
    ])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let event: handoff::api::harness::SessionBound =
        serde_json::from_str(&row.get::<_, String>(2)?)?;
    if row.get::<_, Option<String>>(3)?.as_ref() != Some(&event.session_id)
        || event.event_id != row.get::<_, String>(0)?
        || event.revision != 1
        || event.revision != row.get::<_, i64>(1)?
        || rows.next()?.is_some()
    {
        return Ok(None);
    }
    let claims: i64 = db.query_row(
        "SELECT count(*) FROM harness_event
         WHERE kind='SessionBound' AND json_extract(payload,'$.sessionId')=?",
        [&event.session_id],
        |r| r.get(0),
    )?;
    Ok((claims == 1).then_some(event.session_id))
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
