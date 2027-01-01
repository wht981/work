use super::access::{
    begin, db_err, hidden, invalid, parse_now, require_perm, stale, target_mismatch, uncertain,
    visible_run,
};
use super::approval::{check_authority, control_grant};
use super::events::{emit_stop_changed, stream_current};
use super::request::{check_request, fingerprint, insert_request, ok_outcome, replay_id, Dedup};
use super::{
    store, DispatchCaller, ExecutionPort, StopAck, StopRequest, StopView, RUN_ACCEPTED, RUN_FAILED,
    RUN_SUCCEEDED,
};
use handoff::api::execution::{RunStop, StopRun};
use handoff::api::ApiError;

fn stop_to_public(row: &store::StopRow) -> RunStop {
    RunStop {
        id: row.id.clone(),
        run_id: row.run_id.clone(),
        route_id: row.route_id.clone(),
        revision: row.revision,
        state: row.state.clone(),
        effects_ref: row.effects_ref.clone(),
    }
}

impl<P, W> crate::Core<P, W> {
    /// StopRun (dispatch/execute). Records the stop intent after registering
    /// the request, then sends at most once over the exact frozen route.
    pub fn execution_stop_run(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &StopRun,
        port: &mut dyn ExecutionPort,
    ) -> Result<StopView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "execute")?;
        if req.request_id.trim().is_empty() {
            return Err(invalid("requestId 必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let run = store::run(&tx, &req.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        // execute action: only the original actor may stop; a manager may
        // read/write/revoke within the profile but never execute for others.
        if caller.manager || !visible_run(caller, &run) {
            return Err(hidden());
        }
        // Check both deadlines before registering a stop or revealing cached effects.
        check_authority(&tx, &run, now_ms)?;
        let params = fingerprint(&serde_json::json!({
            "runId": req.run_id,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(&tx, &req.request_id, "StopRun", caller, &params)? {
            Dedup::Pending => return Err(uncertain("上次同标识停止状态不明。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let stop = store::stop(&tx, &id).map_err(db_err)?.ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(StopView {
                    stop: stop_to_public(&stop),
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        if req.expected_revision != run.revision {
            return Err(stale("预期修订与当前尝试修订不符。"));
        }
        if run.state != RUN_ACCEPTED || !run.writer_held || run.native_run_id.is_none() {
            return Err(target_mismatch(
                "只能停止已受理、持有写权且原生轮次明确的尝试。",
            ));
        }
        if !stream_current(&tx, &run)? {
            return Err(target_mismatch("连接或实例代次已变化，不能定向停止。"));
        }
        if store::stop_for_run(&tx, &run.id).map_err(db_err)?.is_some() {
            return Err(target_mismatch("该尝试已登记停止，不重复发送。"));
        }
        let stop_id = store::next_id(&tx, "stop", "stop").map_err(db_err)?;
        let stop = store::StopRow {
            id: stop_id.clone(),
            run_id: run.id.clone(),
            route_id: run.route_ref.clone(),
            generation: run.generation,
            revision: 1,
            state: "requested".to_string(),
            effects_ref: None,
        };
        store::stop_insert(&tx, &stop).map_err(db_err)?;
        emit_stop_changed(&tx, now, &stop.id, &stop.run_id, "requested", 1)?;
        insert_request(
            &tx,
            &req.request_id,
            "StopRun",
            caller,
            &params,
            &ok_outcome("stop", &stop.id),
        )?;
        tx.commit().map_err(db_err)?;

        let ack = port.stop(&StopRequest {
            stop_id: stop.id.clone(),
            run_id: stop.run_id.clone(),
            route_id: stop.route_id.clone(),
            generation: stop.generation,
        });
        self.record_stop_ack(now, &stop, ack)
    }

    fn record_stop_ack(
        &self,
        now: &str,
        stop: &store::StopRow,
        ack: StopAck,
    ) -> Result<StopView, ApiError> {
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let current = store::run(&tx, &stop.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        // The port runs outside the transaction. A natural terminal receipt
        // can win before the confirmation arrives. Reject that confirmation
        // without discarding the effects reference or changing the Run.
        let (state, effects) = match ack {
            // A bare port acknowledgement has no independent route proof.
            _ if !stream_current(&tx, &current)? => ("unknown", None),
            StopAck::Confirmed { effects_ref } => {
                let state = match current.state.as_str() {
                    RUN_SUCCEEDED | RUN_FAILED => "rejected",
                    _ => "confirmed",
                };
                (state, effects_ref)
            }
            StopAck::Rejected => ("rejected", None),
            StopAck::Unknown => ("unknown", None),
        };
        store::stop_update(&tx, &stop.id, state, 2, effects.as_deref()).map_err(db_err)?;
        emit_stop_changed(&tx, now, &stop.id, &stop.run_id, state, 2)?;
        let updated = store::stop(&tx, &stop.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        // Persist the acknowledgement even if its effects are now private.
        let authority = control_grant(&tx, &current.grant_id);
        tx.commit().map_err(db_err)?;
        authority?;
        Ok(StopView {
            stop: stop_to_public(&updated),
            replayed: false,
        })
    }
}
