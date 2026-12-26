use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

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
