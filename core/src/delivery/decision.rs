use super::errors::{clarify, closed, correction_required, denied, internal, invalid};
use super::journal::{emit, next_id, Request};
use super::rows::{get_decision, get_point, PointRow};
use super::{
    dedup_ids, eligibility, support, Access, Clock, DeliveryApi, DeliveryEvent,
    RecordDecisionOutcome,
};
use handoff::api::delivery::RecordDecision;
use handoff::api::ApiError;
use rusqlite::{params, Connection, Transaction};

const STATE_PENDING: &str = "pending";
const STATE_DEFERRED: &str = "deferred";
const STATE_ADOPTED: &str = "adopted";
const STATE_RETURNED: &str = "returned";
const STATE_ACCEPTED: &str = "accepted";

const FLOW: &[(&str, &[(&str, &str)])] = &[
    (
        STATE_PENDING,
        &[
            ("defer", STATE_DEFERRED),
            ("return", STATE_RETURNED),
            ("adopt", STATE_ADOPTED),
            ("accept", STATE_ACCEPTED),
        ],
    ),
    (
        STATE_DEFERRED,
        &[("resume", STATE_PENDING), ("return", STATE_RETURNED)],
    ),
    (
        STATE_ADOPTED,
        &[("accept", STATE_ACCEPTED), ("return", STATE_RETURNED)],
    ),
];

const ACTIONS: &[&str] = &["defer", "return", "adopt", "accept", "resume"];

fn flow_next(state: &str, action: &str) -> Option<&'static str> {
    FLOW.iter()
        .find(|(s, _)| *s == state)?
        .1
        .iter()
        .find(|(a, _)| *a == action)
        .map(|(_, n)| *n)
}

pub(super) fn allowed_actions(state: &str) -> Vec<String> {
    FLOW.iter()
        .find(|(s, _)| *s == state)
        .map(|(_, edges)| edges.iter().map(|(a, _)| a.to_string()).collect())
        .unwrap_or_default()
}

pub(super) fn is_open(state: &str) -> bool {
    FLOW.iter().any(|(name, _)| *name == state)
}

impl DeliveryApi {
    pub(super) fn is_owner(&self, access: &Access) -> bool {
        !self.owner_id.trim().is_empty() && access.actor_id == self.owner_id
    }

    /// Batch decisions over decision points: every row is verified and
    /// applied inside one immediate transaction, so any rejection leaves
    /// zero partial writes. Rows pair `pointIds / expectedRevisions /
    /// deliveryIds / targetIds / versions` by index; one batch carries one
    /// criterion, one action and one reason. Corrections add same-order
    /// `supersedesIds` and always require a non-blank reason.
    pub fn record_decision(
        &self,
        db: &mut Connection,
        access: &Access,
        clock: &dyn Clock,
        input: &RecordDecision,
    ) -> Result<RecordDecisionOutcome, ApiError> {
        access.write.require("决定")?;
        // Decisions and corrections are the owner's explicit acts only.
        if !self.is_owner(access) {
            return Err(denied("判断与纠正限本人显式操作。"));
        }
        let request =
            Request::freeze(&input.request_id, "RecordDecision", &access.actor_id, input)?;

        validate_input(input)?;
        request.run(db, |tx| {
            let rows = eligible_rows(tx, input)?;
            check_transitions(input, &rows)?;
            let bases = support::allocate(tx, input, &rows)?;
            if let Some(previous) = &input.supersedes_ids {
                check_corrections(tx, &input.action, previous, &bases)?;
            }
            apply(tx, clock, &access.actor_id, input, &rows, &bases)
        })
    }
}

fn validate_input(input: &RecordDecision) -> Result<(), ApiError> {
    let n = input.point_ids.len();
    if n == 0
        || input.expected_revisions.len() != n
        || input.delivery_ids.len() != n
        || input.target_ids.len() != n
        || input.versions.len() != n
    {
        return Err(invalid("各点、修订、交付、目标与版本必须非空且等长配对。"));
    }
    if dedup_ids(&input.point_ids).len() != n {
        return Err(clarify("同一批不能重复包含同一判断点。"));
    }
    if !ACTIONS.contains(&input.action.as_str()) {
        return Err(invalid(format!("未知决定动作 {}。", input.action)));
    }
    if input.criterion.trim().is_empty() {
        return Err(invalid("标准不能为空。"));
    }
    if let Some(supersedes) = &input.supersedes_ids {
        if supersedes.len() != n {
            return Err(correction_required("supersedesIds 必须与各点同序等长。"));
        }
        if input.reason.trim().is_empty() {
            return Err(correction_required("一切纠正都必须给出非空理由。"));
        }
        if !["return", "accept", "adopt"].contains(&input.action.as_str()) {
            return Err(correction_required("纠正只能显式重判为采纳、退回或验收。"));
        }
    }
    if input.action == "resume" && !input.reason.is_empty() {
        return Err(invalid("恢复理由必须为空。"));
    }
    if input.action == "return" && input.reason.trim().is_empty() {
        return Err(invalid("退回必须给出具体理由。"));
    }

    Ok(())
}

fn eligible_rows(tx: &Transaction, input: &RecordDecision) -> Result<Vec<PointRow>, ApiError> {
    let mut rows = Vec::new();
    for (i, point_id) in input.point_ids.iter().enumerate() {
        let row = eligibility::current_point(tx, input, i)?;
        let state = row.point.state.as_str();
        if !is_open(state) && !matches!(state, STATE_RETURNED | STATE_ACCEPTED) {
            return Err(invalid(format!("判断点 {point_id} 状态不可支持。")));
        }
        rows.push(row);
    }
    Ok(rows)
}

fn check_transitions(input: &RecordDecision, rows: &[PointRow]) -> Result<(), ApiError> {
    if let Some(supersedes) = &input.supersedes_ids {
        for (i, row) in rows.iter().enumerate() {
            let state = rows[i].point.state.as_str();
            if ![STATE_ADOPTED, STATE_RETURNED, STATE_ACCEPTED].contains(&state) {
                return Err(correction_required(format!(
                    "判断点 {} 当前没有可纠正的有效决定。",
                    row.point.id
                )));
            }
            if row.point.decision_id.as_deref() != Some(supersedes[i].as_str()) {
                return Err(correction_required(format!(
                    "{} 不是判断点 {} 的当前有效决定。",
                    supersedes[i], row.point.id
                )));
            }
        }
    } else {
        for row in rows {
            let state = row.point.state.as_str();
            if state == STATE_ACCEPTED || state == STATE_RETURNED {
                return Err(closed(format!(
                    "判断点 {} 已是终态，只读原结论；确需纠正请显式给出被纠正记录。",
                    row.point.id
                )));
            }
            if flow_next(state, &input.action).is_none() {
                return Err(closed(format!(
                    "状态 {state} 不允许动作 {}。",
                    input.action
                )));
            }
        }
    }

    Ok(())
}

fn check_corrections(
    tx: &Transaction,
    action: &str,
    previous: &[String],
    bases: &[Vec<String>],
) -> Result<(), ApiError> {
    for (id, basis) in previous.iter().zip(bases) {
        let old = get_decision(tx, id)?.ok_or_else(|| internal("decision lost"))?;
        if old.action == action {
            let mut old_basis = old.evidence_ids;
            let mut new_basis = basis.clone();
            old_basis.sort();
            new_basis.sort();
            if action == "return" {
                return Err(closed("已退回的判断点不能再次退回。"));
            }
            if old_basis == new_basis {
                return Err(closed("纠正必须改变结论或依据。"));
            }
        }
    }

    Ok(())
}

fn apply(
    tx: &Transaction,
    clock: &dyn Clock,
    actor: &str,
    input: &RecordDecision,
    rows: &[PointRow],
    bases: &[Vec<String>],
) -> Result<RecordDecisionOutcome, ApiError> {
    let correction = input.supersedes_ids.is_some();
    // Apply: one decision per row, point revision and state advance,
    // events share the same transaction.
    let at = clock.now();
    let mut decisions = Vec::new();
    let mut points = Vec::new();
    let mut events = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let point = &row.point;
        // Corrections re-judge from the point's pre-conclusion state.
        let from = if correction {
            STATE_PENDING
        } else {
            point.state.as_str()
        };
        let next = flow_next(from, &input.action)
            .ok_or_else(|| closed(format!("状态 {from} 不允许动作 {}。", input.action)))?;
        let decision_id = next_id(tx, "dec")?;
        let new_revision = point.revision + 1;
        let supersedes_id = input.supersedes_ids.as_ref().map(|ids| ids[i].clone());
        let keep_conclusion = matches!(input.action.as_str(), "return" | "adopt" | "accept");
        tx.execute(
            "INSERT INTO dapi_decisions VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                decision_id,
                point.id,
                point.delivery_id,
                point.target_id,
                point.version,
                point.criterion,
                actor,
                input.action,
                serde_json::to_string(&bases[i]).map_err(internal)?,
                input.reason,
                new_revision,
                supersedes_id,
                at,
            ],
        )
        .map_err(internal)?;
        tx.execute(
            "UPDATE dapi_points SET revision=?1, state=?2, decision_id=?3 WHERE id=?4",
            params![
                new_revision,
                next,
                if keep_conclusion {
                    Some(decision_id.clone())
                } else {
                    None
                },
                point.id,
            ],
        )
        .map_err(internal)?;
        let decision = get_decision(tx, &decision_id)?.ok_or_else(|| internal("decision lost"))?;
        let updated = get_point(tx, &point.id)?.ok_or_else(|| internal("point lost"))?;
        events.push(emit(
            tx,
            clock,
            &DeliveryEvent::DecisionRecorded(handoff::api::delivery::DecisionRecorded {
                event_id: String::new(),
                decision_id: decision_id.clone(),
                point_id: point.id.clone(),
                delivery_id: point.delivery_id.clone(),
                version: point.version.clone(),
                revision: new_revision,
                recorded_at: at.clone(),
            }),
        )?);
        decisions.push(decision);
        points.push(updated.point);
    }

    Ok(RecordDecisionOutcome {
        decisions,
        points,
        events,
    })
}
