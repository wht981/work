use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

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
