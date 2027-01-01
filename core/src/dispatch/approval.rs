use super::access::{
    begin, db_err, expired, hidden, invalid, parse_now, passed, require_perm, stale,
    target_mismatch, uncertain, visible_run, withdrawn,
};
use super::events::{emit_approval_changed, pending_current, stream_current};
use super::request::{check_request, fingerprint, insert_request, ok_outcome, replay_id, Dedup};
use super::time::parse_rfc3339_millis;
use super::{
    store, AnswerAck, AnswerView, ApprovalAnswerRequest, DispatchCaller, ExecutionPort,
    RunApprovalObservation, APPROVAL_INVALID, APPROVAL_PENDING, APPROVAL_RESOLVED,
    APPROVAL_UNKNOWN, DECISION_ALLOW, DECISION_DENY, RUN_ACCEPTED,
};
use handoff::api::execution::{AnswerRunApproval, RunApproval};
use handoff::api::ApiError;
use rusqlite::Transaction;

fn approval_to_public(row: &store::ApprovalRow) -> RunApproval {
    RunApproval {
        id: row.id.clone(),
        run_id: row.run_id.clone(),
        revision: row.revision,
        route_id: row.route_id.clone(),
        item_id: row.item_id.clone(),
        native_approval_id: row.native_approval_id.clone(),
        scope_id: row.scope_id.clone(),
        expires_at: row.expires_at.clone(),
        state: row.state.clone(),
    }
}

impl<P, W> crate::Core<P, W> {
    /// Trusted adapter seam: record one pending native run approval.
    pub fn execution_record_run_approval(
        &self,
        now: &str,
        obs: &RunApprovalObservation,
    ) -> Result<RunApproval, ApiError> {
        let now_ms = parse_now(now)?;
        if obs.run_id.trim().is_empty()
            || obs.route_id.trim().is_empty()
            || obs.item_id.trim().is_empty()
            || obs.native_approval_id.trim().is_empty()
            || obs.scope_id.trim().is_empty()
        {
            return Err(invalid("审批观测的必要字段必须非空。"));
        }
        let expires_at_ms = parse_rfc3339_millis(&obs.expires_at)
            .ok_or_else(|| invalid("审批有效期必须是合法 RFC3339 时间戳。"))?;
        if passed(now_ms, expires_at_ms) {
            return Err(expired("审批请求已过有效期。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let run = store::run(&tx, &obs.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if run.state != RUN_ACCEPTED
            || run.route_ref != obs.route_id
            || run.generation != obs.generation
            || run.scope_id != obs.scope_id
        {
            return Err(target_mismatch(
                "审批必须绑定已受理且路由、代次、范围一致的尝试。",
            ));
        }
        if !pending_current(&tx, &run)? {
            return Err(stale("审批属于旧连接代次。"));
        }
        if let Some(existing) = store::approval_by_key(
            &tx,
            &obs.run_id,
            &obs.route_id,
            obs.generation,
            &obs.item_id,
            &obs.native_approval_id,
        )
        .map_err(db_err)?
        {
            tx.commit().map_err(db_err)?;
            return Ok(approval_to_public(&existing));
        }
        let row = store::ApprovalRow {
            id: store::next_id(&tx, "approval", "approval").map_err(db_err)?,
            run_id: obs.run_id.clone(),
            revision: 1,
            route_id: obs.route_id.clone(),
            generation: obs.generation,
            item_id: obs.item_id.clone(),
            native_approval_id: obs.native_approval_id.clone(),
            scope_id: obs.scope_id.clone(),
            expires_at: obs.expires_at.clone(),
            expires_at_ms,
            state: APPROVAL_PENDING.to_string(),
            decision: None,
        };
        store::approval_insert(&tx, &row).map_err(db_err)?;
        emit_approval_changed(&tx, now, &row.id, &row.run_id, APPROVAL_PENDING, 1)?;
        tx.commit().map_err(db_err)?;
        Ok(approval_to_public(&row))
    }

    /// Trusted observation for the original local approval ID, including
    /// native resolution after a rejected answer. Never sends an answer.
    pub fn execution_resolve_approval_externally(
        &self,
        now: &str,
        approval_id: &str,
        decision: &str,
    ) -> Result<RunApproval, ApiError> {
        let _now_ms = parse_now(now)?;
        if decision != DECISION_ALLOW && decision != DECISION_DENY {
            return Err(invalid("decision 只能是 allow 或 deny。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let approval = store::approval(&tx, approval_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if approval.state == APPROVAL_RESOLVED {
            tx.commit().map_err(db_err)?;
            return Ok(approval_to_public(&approval));
        }
        let new_revision = approval.revision + 1;
        store::approval_update(
            &tx,
            &approval.id,
            APPROVAL_RESOLVED,
            new_revision,
            Some(decision),
        )
        .map_err(db_err)?;
        emit_approval_changed(
            &tx,
            now,
            &approval.id,
            &approval.run_id,
            APPROVAL_RESOLVED,
            new_revision,
        )?;
        store::release_writer_if_idle(&tx, &approval.run_id).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        let updated = store::approval(&self.db, approval_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        Ok(approval_to_public(&updated))
    }

    /// AnswerRunApproval (approve/approve). One answer for the original
    /// approval; resolved, expired, withdrawn or old-generation answers are
    /// refused with zero external call and no state change.
    pub fn execution_answer_approval(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &AnswerRunApproval,
        port: &mut dyn ExecutionPort,
    ) -> Result<AnswerView, ApiError> {
        let (answer, grant_id) = match reserve_answer(&self.db, caller, now, req)? {
            Reservation::Replay(approval) => {
                return Ok(AnswerView {
                    approval,
                    replayed: true,
                })
            }
            Reservation::Send(answer, grant_id) => (answer, grant_id),
        };
        let ack = port.answer_approval(&answer);
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let current = store::approval(&tx, &answer.approval_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let run = store::run(&tx, &answer.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let state = match ack {
            _ if !stream_current(&tx, &run)? => APPROVAL_UNKNOWN,
            AnswerAck::Resolved => APPROVAL_RESOLVED,
            AnswerAck::Unknown => APPROVAL_UNKNOWN,
            AnswerAck::Rejected => APPROVAL_INVALID,
        };
        // The native side may have resolved the approval during the call.
        // Only the still-outstanding reservation can consume this reply.
        if current.state == APPROVAL_UNKNOWN && state != APPROVAL_UNKNOWN {
            let revision = current.revision + 1;
            let decision = (state == APPROVAL_RESOLVED).then_some(req.decision.as_str());
            store::approval_update(&tx, &current.id, state, revision, decision).map_err(db_err)?;
            emit_approval_changed(&tx, now, &current.id, &answer.run_id, state, revision)?;
            store::release_writer_if_idle(&tx, &answer.run_id).map_err(db_err)?;
        }
        store::request_finish(
            &tx,
            &req.request_id,
            &ok_outcome("approval", &answer.approval_id),
        )
        .map_err(db_err)?;
        let updated = store::approval(&tx, &answer.approval_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        // A withdrawal while the port was running fences disclosure, but
        // must never roll back the observed decision or restore a retry.
        let authority = control_grant(&tx, &grant_id);
        tx.commit().map_err(db_err)?;
        authority?;
        Ok(AnswerView {
            approval: approval_to_public(&updated),
            replayed: false,
        })
    }
}

enum Reservation {
    Replay(RunApproval),
    Send(ApprovalAnswerRequest, String),
}

fn reserve_answer(
    db: &rusqlite::Connection,
    caller: &DispatchCaller,
    now: &str,
    req: &AnswerRunApproval,
) -> Result<Reservation, ApiError> {
    let now_ms = parse_now(now)?;
    require_perm(caller, "approve")?;
    if req.decision != DECISION_ALLOW && req.decision != DECISION_DENY {
        return Err(invalid("decision 只能是 allow 或 deny。"));
    }
    let tx = begin(db)?;
    store::ensure(&tx).map_err(db_err)?;
    let approval = store::approval(&tx, &req.approval_id)
        .map_err(db_err)?
        .ok_or_else(hidden)?;
    let run = store::run(&tx, &approval.run_id)
        .map_err(db_err)?
        .ok_or_else(hidden)?;
    if caller.manager || !visible_run(caller, &run) {
        return Err(hidden());
    }

    let scope = check_authority(&tx, &run, now_ms)?;
    let params = fingerprint(&serde_json::json!({
        "approvalId": req.approval_id,
        "expectedRevision": req.expected_revision,
        "decision": req.decision,
    }))?;
    match check_request(&tx, &req.request_id, "AnswerRunApproval", caller, &params)? {
        Dedup::Pending => return Err(uncertain("审批答复状态不明，保留 unknown，不重答。")),
        Dedup::Replay(outcome) => {
            let id = replay_id(&outcome)?;
            let current = store::approval(&tx, &id)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            tx.commit().map_err(db_err)?;

            return Ok(Reservation::Replay(approval_to_public(&current)));
        }
        Dedup::None => {}
    }

    check_pending(&approval, req.expected_revision, now_ms)?;
    if run.state != RUN_ACCEPTED || !run.writer_held || approval.scope_id != scope.id {
        return Err(target_mismatch("原尝试已结束或不再持有该范围的写权。"));
    }
    if run.native_run_id.is_none() {
        return Err(target_mismatch("无法核实原生轮次，不答复审批。"));
    }
    if store::target_version(&tx, &scope.target_id)
        .map_err(db_err)?
        .as_deref()
        != Some(run.target_version.as_str())
    {
        return Err(stale("原审批的目标版本已变化或无法核实。"));
    }
    if approval.generation != run.generation
        || approval.route_id != run.route_ref
        || !stream_current(&tx, &run)?
    {
        return Err(target_mismatch(
            "审批属于旧连接或旧代次，禁止转给当前窗口。",
        ));
    }
    // Occupy the complete route and request before calling the port.
    let occupied_revision = approval.revision + 1;
    store::approval_update(&tx, &approval.id, APPROVAL_UNKNOWN, occupied_revision, None)
        .map_err(db_err)?;
    emit_approval_changed(
        &tx,
        now,
        &approval.id,
        &approval.run_id,
        APPROVAL_UNKNOWN,
        occupied_revision,
    )?;
    insert_request(
        &tx,
        &req.request_id,
        "AnswerRunApproval",
        caller,
        &params,
        "pending",
    )?;
    tx.commit().map_err(db_err)?;

    Ok(Reservation::Send(
        ApprovalAnswerRequest {
            approval_id: approval.id.clone(),
            run_id: approval.run_id.clone(),
            route_id: approval.route_id.clone(),
            generation: approval.generation,
            item_id: approval.item_id.clone(),
            native_approval_id: approval.native_approval_id.clone(),
            decision: req.decision.clone(),
        },
        run.grant_id,
    ))
}

/// Both native controls can outlive their initial authorization check.
pub(super) fn control_grant(
    tx: &Transaction<'_>,
    grant_id: &str,
) -> Result<store::GrantRow, ApiError> {
    let grant = store::grant(tx, grant_id)
        .map_err(db_err)?
        .ok_or_else(hidden)?;
    if grant.revoked {
        return Err(withdrawn("许可已撤回，禁止新控制和读取旧结果。"));
    }
    Ok(grant)
}

/// Check the underlying execution grant and scope even for local replays.
pub(super) fn check_authority(
    tx: &Transaction<'_>,
    run: &store::RunRow,
    now_ms: i64,
) -> Result<store::ScopeRow, ApiError> {
    let grant = control_grant(tx, &run.grant_id)?;
    if passed(now_ms, grant.expires_at_ms) {
        return Err(expired("执行许可已过有效期，禁止控制和读取旧结果。"));
    }
    let scope = store::scope(tx, &run.scope_id)
        .map_err(db_err)?
        .ok_or_else(hidden)?;
    if passed(now_ms, scope.expires_at_ms) {
        return Err(expired("执行范围已过有效期，禁止控制和读取旧结果。"));
    }

    Ok(scope)
}

/// Fresh answers only. Never extend a native deadline to the grant's TTL.
fn check_pending(
    approval: &store::ApprovalRow,
    expected_revision: i64,
    now_ms: i64,
) -> Result<(), ApiError> {
    if expected_revision != approval.revision {
        return Err(stale("预期修订与当前审批修订不符。"));
    }
    if approval.state != APPROVAL_PENDING {
        return Err(target_mismatch(
            "原审批已解决、失效或结果不明，拒绝再次答复。",
        ));
    }
    if passed(now_ms, approval.expires_at_ms) {
        return Err(expired("审批已过期，拒绝答复。"));
    }
    Ok(())
}
