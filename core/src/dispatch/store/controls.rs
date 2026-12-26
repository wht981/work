use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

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
