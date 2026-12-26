use super::access::{
    begin, db_err, expired, hidden, invalid, not_permitted, parse_now, passed, request_mismatch,
    require_perm, stale, target_mismatch, uncertain, visible_run, withdrawn,
};
use super::events::emit_return_changed;
use super::request::{check_request, fingerprint, insert_request, ok_outcome, replay_id, Dedup};
use super::{
    store, DispatchCaller, ExecutionPort, ReturnAck, ReturnProof, ToolReturnRequest,
    ToolReturnView, RUN_ACCEPTED, RUN_SUCCEEDED,
};
use handoff::api::execution::{ReturnToolResult, ToolReturn};
use handoff::api::ApiError;
use rusqlite::Transaction;

pub(super) fn return_to_public(row: &store::ToolReturnRow) -> ToolReturn {
    ToolReturn {
        id: row.id.clone(),
        run_id: row.run_id.clone(),
        call_id: row.call_id.clone(),
        review_run_id: row.review_run_id.clone(),
        delivery_id: row.delivery_id.clone(),
        version: row.version.clone(),
        route_id: row.route_id.clone(),
        revision: row.revision,
        state: row.state.clone(),
    }
}

impl<P, W> crate::Core<P, W> {
    /// Trusted seam: record one waiting tool call owned by the waiting run.
    pub fn execution_record_waiting_call(
        &self,
        call_id: &str,
        run_id: &str,
        route_id: &str,
        generation: i64,
    ) -> Result<(), ApiError> {
        if call_id.trim().is_empty() || run_id.trim().is_empty() || route_id.trim().is_empty() {
            return Err(invalid("等待调用的标识必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let run = store::run(&tx, run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if run.state != RUN_ACCEPTED || run.route_ref != route_id || run.generation != generation {
            return Err(target_mismatch(
                "等待调用必须属于已受理且路由、代次一致的尝试。",
            ));
        }
        let current = store::generation(&tx, route_id)
            .map_err(db_err)?
            .unwrap_or(run.generation);
        if current != generation {
            return Err(stale("等待调用属于旧连接代次。"));
        }
        if let Some(existing) = store::waiting_call(&tx, call_id).map_err(db_err)? {
            if existing.run_id == run_id
                && existing.route_id == route_id
                && existing.generation == generation
            {
                tx.commit().map_err(db_err)?;
                return Ok(());
            }
            return Err(request_mismatch());
        }
        store::waiting_call_insert(
            &tx,
            &store::WaitingCallRow {
                call_id: call_id.to_string(),
                run_id: run_id.to_string(),
                route_id: route_id.to_string(),
                generation,
            },
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// ReturnToolResult (disclose/disclose). Occupies the unique return slot
    /// before the single external send; unknown remains unknown and no replay
    /// or new request can resend.
    pub fn execution_return_tool_result(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReturnToolResult,
        port: &mut dyn ExecutionPort,
    ) -> Result<ToolReturnView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "disclose")?;
        if req.request_id.trim().is_empty() {
            return Err(invalid("requestId 必须非空。"));
        }
        for (label, value) in [
            ("runId", &req.run_id),
            ("callId", &req.call_id),
            ("reviewRunId", &req.review_run_id),
            ("deliveryId", &req.delivery_id),
            ("version", &req.version),
        ] {
            if value.trim().is_empty() {
                return Err(invalid(format!("{label} 必须非空。")));
            }
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let waiting = store::run(&tx, &req.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        // disclose action: only the original actor may disclose; a manager
        // cannot act for another principal.
        if !visible_run(caller, &waiting) || caller.actor_id != waiting.actor_id {
            return Err(hidden());
        }
        // Precise disclose permit bound to the reviewed result, version and
        // the waiting run's trusted subject (source/account/profile/actor).
        match store::disclose_grant(
            &tx,
            &waiting.source_id,
            &waiting.account_id,
            &waiting.profile_id,
            &waiting.actor_id,
            &req.review_run_id,
            &req.version,
        )
        .map_err(db_err)?
        {
            None => return Err(not_permitted("缺少绑定该复核结果、版本与主体的披露许可。")),
            Some(grant) if grant.revoked => {
                return Err(withdrawn("披露许可已撤回，不交还结果。"));
            }
            Some(grant) if passed(now_ms, grant.expires_at_ms) => {
                return Err(expired("披露许可已过期，不恢复旧批准。"));
            }
            Some(_) => {}
        }
        let params = fingerprint(&serde_json::json!({
            "runId": req.run_id,
            "callId": req.call_id,
            "reviewRunId": req.review_run_id,
            "deliveryId": req.delivery_id,
            "version": req.version,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(&tx, &req.request_id, "ReturnToolResult", caller, &params)? {
            Dedup::Pending => return Err(uncertain("上次同标识交还状态不明。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let ret = store::tool_return(&tx, &id)
                    .map_err(db_err)?
                    .ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(ToolReturnView {
                    tool_return: return_to_public(&ret),
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        if req.expected_revision != waiting.revision {
            return Err(stale("预期修订与当前等待尝试修订不符。"));
        }
        if waiting.state != RUN_ACCEPTED {
            return Err(target_mismatch("原等待尝试已结束或无等待通道，不交还。"));
        }
        let Some(waiting_call) = store::waiting_call(&tx, &req.call_id).map_err(db_err)? else {
            return Err(target_mismatch("未找到属于该等待尝试的原工具调用。"));
        };
        if waiting_call.run_id != waiting.id
            || waiting_call.route_id != waiting.route_ref
            || waiting_call.generation != waiting.generation
        {
            return Err(target_mismatch("等待调用归属或路由不一致。"));
        }
        let generation = store::generation(&tx, &waiting.route_ref)
            .map_err(db_err)?
            .unwrap_or(waiting.generation);
        if generation != waiting.generation {
            return Err(target_mismatch("连接代次已变化，不能向旧通道交还。"));
        }
        let Some(review) = store::run(&tx, &req.review_run_id).map_err(db_err)? else {
            return Err(target_mismatch("复核尝试不存在或已失效。"));
        };
        if !visible_run(caller, &review)
            || review.state != RUN_SUCCEEDED
            || review.target_version != req.version
            || review.parent_run_id.as_deref() != Some(waiting.id.as_str())
        {
            return Err(target_mismatch(
                "复核未完成、版本不符或与等待尝试无直接关联。",
            ));
        }
        if store::tool_return_by_call(&tx, &req.call_id)
            .map_err(db_err)?
            .is_some()
        {
            return Err(target_mismatch("该调用交还位已占用，不重复发送。"));
        }
        let return_id = store::next_id(&tx, "return", "return").map_err(db_err)?;
        let row = store::ToolReturnRow {
            id: return_id.clone(),
            run_id: waiting.id.clone(),
            call_id: req.call_id.clone(),
            review_run_id: req.review_run_id.clone(),
            delivery_id: req.delivery_id.clone(),
            version: req.version.clone(),
            route_id: waiting.route_ref.clone(),
            generation: waiting.generation,
            revision: 1,
            state: "unknown".to_string(),
            source_id: waiting.source_id.clone(),
            account_id: waiting.account_id.clone(),
            profile_id: waiting.profile_id.clone(),
        };
        store::tool_return_insert(&tx, &row).map_err(db_err)?;
        emit_return_changed(&tx, now, &row.id, &row.run_id, "unknown", 1)?;
        insert_request(
            &tx,
            &req.request_id,
            "ReturnToolResult",
            caller,
            &params,
            &ok_outcome("return", &row.id),
        )?;
        tx.commit().map_err(db_err)?;

        let ack = port.return_result(&ToolReturnRequest {
            return_id: row.id.clone(),
            run_id: row.run_id.clone(),
            call_id: row.call_id.clone(),
            review_run_id: row.review_run_id.clone(),
            delivery_id: row.delivery_id.clone(),
            version: row.version.clone(),
            route_id: row.route_id.clone(),
            generation: row.generation,
            source_id: row.source_id.clone(),
            account_id: row.account_id.clone(),
            profile_id: row.profile_id.clone(),
        });
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if let ReturnAck::Received(proof) = ack {
            // Re-read inside the transaction: if another path already moved
            // the return to received, never emit a duplicate state event.
            if let Some(current) = store::tool_return(&tx, &row.id).map_err(db_err)? {
                apply_return_proof(&tx, now, &current, proof)?;
            }
        }
        tx.commit().map_err(db_err)?;
        let updated = store::tool_return(&self.db, &row.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        Ok(ToolReturnView {
            tool_return: return_to_public(&updated),
            replayed: false,
        })
    }
}

/// Both direct acknowledgements and dedicated lookups must match the
/// entire frozen tuple and observe an unconfirmed return in this transaction.
pub(super) fn apply_return_proof(
    tx: &Transaction<'_>,
    now: &str,
    current: &store::ToolReturnRow,
    proof: ReturnProof,
) -> Result<(), ApiError> {
    let expected = ReturnProof {
        source_id: current.source_id.clone(),
        account_id: current.account_id.clone(),
        profile_id: current.profile_id.clone(),
        route_id: current.route_id.clone(),
        generation: current.generation,
        run_id: current.run_id.clone(),
        call_id: current.call_id.clone(),
        review_run_id: current.review_run_id.clone(),
        delivery_id: current.delivery_id.clone(),
        version: current.version.clone(),
    };
    if proof == expected && current.state == "unknown" {
        store::tool_return_update(tx, &current.id, "received", current.revision + 1)
            .map_err(db_err)?;
        emit_return_changed(
            tx,
            now,
            &current.id,
            &current.run_id,
            "received",
            current.revision + 1,
        )?;
    }
    Ok(())
}
