//! Older versions could merge a different delivery into this mirror.
//! A newer revision alone is not evidence that the frozen target received it.
use super::{matches_record, Target, ACTION};
use crate::coordination::store::{journal, returns::ReturnRow};
use crate::coordination::{uncertain, CoordResult, ReconcileReturnView, StepReturnView};
use handoff::api::execution::{ReturnToolResult, ToolReturn};
use rusqlite::Connection;

// The original request predates any later mirror update. Its version and
// ownership must agree with the saved response, even on a fresh query.
fn original_proof(row: &ReturnRow, params: &str, result: &str) -> Option<ToolReturn> {
    let (step, request): (String, ReturnToolResult) = serde_json::from_str(params).ok()?;
    let saved: StepReturnView = serde_json::from_str(result).ok()?;
    if step != row.step_id
        || saved.step_id != step
        || saved.proposal_id != row.proposal_id
        || !Target::from(&request).matches(&saved.tool_return)
    {
        return None;
    }
    Some(saved.tool_return)
}

pub(in crate::coordination::domain) fn verify_history(
    db: &Connection,
    row: &ReturnRow,
) -> CoordResult<()> {
    let mut origin = false;
    let mut current = false;
    let valid = journal::check_return_results(
        db,
        ACTION,
        super::super::reconcile::ACTION,
        &row.step_id,
        &row.return_id,
        |initial, params, json| {
            let proof = if initial {
                original_proof(row, params, json)
            } else {
                serde_json::from_str::<ReconcileReturnView>(json)
                    .ok()
                    .map(|view| view.tool_return)
            };
            let Some(saved) = proof else {
                return false;
            };
            if !matches_record(row, &saved) || saved.revision > row.revision {
                return false;
            }
            if saved.revision == row.revision {
                if saved.state != row.state {
                    return false;
                }
                current = true;
            }
            origin |= initial;
            true
        },
    );
    if !matches!(valid, Ok(true)) || !origin || !current {
        return Err(uncertain(
            "历史交还凭据缺失或相互矛盾，保留原记录，禁止补送或接管。",
        ));
    }
    Ok(())
}
