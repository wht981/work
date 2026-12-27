use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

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

/// Multiple children in older data are ambiguous. Never pick one by row order.
pub fn child_for_step(db: &Connection, step_id: &str) -> Result<Option<String>> {
    let mut stmt =
        db.prepare("SELECT child_run_id FROM coordination_step_run WHERE step_id=?1 LIMIT 2")?;
    let mut rows = stmt.query([step_id])?;
    let child = rows.next()?.map(|row| row.get(0)).transpose()?;
    anyhow::ensure!(rows.next()?.is_none(), "步骤存在多个子 Run，须先核对。");
    Ok(child)
}

/// Only read reservations, never unrelated proposal or return payloads.
pub fn reserved_steps(db: &Connection, action: &str) -> Result<Vec<String>> {
    let mut stmt = db.prepare("SELECT request_id FROM coordination_request WHERE action=?1")?;
    let rows = stmt.query_map([action], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The legacy link entry point has no confirmation ID. Resolve exactly one
/// selection by this principal for the proposal, without decoding replies.
pub fn selection_request(
    db: &Connection,
    principal: &str,
    proposal: &str,
) -> Result<Option<String>> {
    let mut stmt = db.prepare(
        "SELECT request_id FROM coordination_request
         WHERE action='SelectCoordination' AND principal_key=?1
         AND CASE WHEN json_valid(params) THEN
             json_extract(params,'$.proposalId')=?2 AND json_extract(params,'$.choice')='select'
         END LIMIT 2",
    )?;
    let mut rows = stmt.query(params![principal, proposal])?;
    let id = rows.next()?.map(|row| row.get(0)).transpose()?;
    Ok(if rows.next()?.is_none() { id } else { None })
}
