use anyhow::Result;
use handoff::api::coordination::{CoordinationProposal, CoordinationStep};
use rusqlite::{params, Connection, OptionalExtension};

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
