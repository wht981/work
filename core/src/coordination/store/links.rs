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
