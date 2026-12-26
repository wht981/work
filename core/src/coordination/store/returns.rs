use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug)]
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
