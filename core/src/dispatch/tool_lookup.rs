use super::access::{begin, db_err, hidden, invalid, parse_now, require_perm, stale, uncertain};
use super::read_grant::authorize_lookup;
use super::request::{
    check_request, fingerprint, insert_request, ok_outcome, pending_reconcile, replay_id, Dedup,
};
use super::tool_return::{apply_return_proof, return_to_public};
use super::{
    store, DispatchCaller, ReconcilePort, ReturnReconcileRequest, ToolReturnReconcileView,
};
use handoff::api::execution::ReconcileToolReturn;
use handoff::api::ApiError;

impl<P, W> crate::Core<P, W> {
    /// ReconcileToolReturn (query/external_read). Uses only the dedicated
    /// side-effect-free return path; a Run receipt never substitutes for it.
    pub fn execution_reconcile_tool_return(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReconcileToolReturn,
        port: &mut dyn ReconcilePort,
    ) -> Result<ToolReturnReconcileView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "read")?;
        require_perm(caller, "external_read")?;
        if req.request_id.trim().is_empty() {
            return Err(invalid("requestId 必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let ret = store::tool_return(&tx, &req.return_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let waiting = store::run(&tx, &ret.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;

        authorize_lookup(&tx, caller, &waiting, now_ms)?;
        let params = fingerprint(&serde_json::json!({
            "returnId": req.return_id,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(&tx, &req.request_id, "ReconcileToolReturn", caller, &params)? {
            Dedup::Pending => {
                return Err(uncertain(
                    "上次同标识交还核对中断，结果未知，禁止重复外调。",
                ))
            }
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let current = store::tool_return(&tx, &id)
                    .map_err(db_err)?
                    .ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(ToolReturnReconcileView {
                    tool_return: return_to_public(&current),
                    queried: false,
                    replayed: true,
                    reason: Some("重复核对标识只重读本地结果。".to_string()),
                });
            }
            Dedup::None => {}
        }
        if req.expected_revision != ret.revision {
            return Err(stale("预期修订与当前交还修订不符，零查询。"));
        }
        if ret.state != "unknown" {
            insert_request(
                &tx,
                &req.request_id,
                "ReconcileToolReturn",
                caller,
                &params,
                &ok_outcome("return", &ret.id),
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(ToolReturnReconcileView {
                tool_return: return_to_public(&ret),
                queried: false,
                replayed: false,
                reason: Some("交还已确认接收，不再核对。".to_string()),
            });
        }
        if pending_reconcile(&tx, "ReconcileToolReturn", "returnId", &ret.id)? {
            return Err(uncertain("该交还已有核对在途，合并或拒绝重复查询。"));
        }
        let generation = store::generation(&tx, &ret.route_id)
            .map_err(db_err)?
            .unwrap_or(ret.generation);
        let lookup = ReturnReconcileRequest {
            return_id: ret.id.clone(),
            run_id: ret.run_id.clone(),
            call_id: ret.call_id.clone(),
            review_run_id: ret.review_run_id.clone(),
            delivery_id: ret.delivery_id.clone(),
            version: ret.version.clone(),
            route_id: ret.route_id.clone(),
            generation: ret.generation,
            source_id: ret.source_id.clone(),
            account_id: ret.account_id.clone(),
            profile_id: ret.profile_id.clone(),
        };
        if generation != ret.generation || !port.supports_return(&lookup) {
            tx.commit().map_err(db_err)?;
            return Ok(ToolReturnReconcileView {
                tool_return: return_to_public(&ret),
                queried: false,
                replayed: false,
                reason: Some("缺少原通道归属或无副作用专用读路径，零查询。".to_string()),
            });
        }
        insert_request(
            &tx,
            &req.request_id,
            "ReconcileToolReturn",
            caller,
            &params,
            "pending",
        )?;
        tx.commit().map_err(db_err)?;

        let proof = port.lookup_return(&lookup);

        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let current = store::tool_return(&tx, &ret.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if let Some(proof) = proof {
            apply_return_proof(&tx, now, &current, proof)?;
        }
        store::request_finish(&tx, &req.request_id, &ok_outcome("return", &ret.id))
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        let updated = store::tool_return(&self.db, &ret.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        Ok(ToolReturnReconcileView {
            tool_return: return_to_public(&updated),
            queried: true,
            replayed: false,
            reason: None,
        })
    }
}
