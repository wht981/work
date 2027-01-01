use super::access::{
    begin, db_err, hidden, invalid, parse_now, request_mismatch, require_perm, stale, unavailable,
    uncertain, withdrawn,
};
use super::events::stream_current;
use super::read_grant::authorize_lookup;
use super::receipt::apply_observation;
use super::request::{
    check_request, fingerprint, insert_request, ok_outcome, pending_reconcile, replay_id, Dedup,
};
use super::runs::run_to_public;
use super::{store, DispatchCaller, ReconcilePort, ReconcileRequest, ReconcileView, RUN_UNKNOWN};
use handoff::api::execution::ReconcileRun;
use handoff::api::ApiError;
use rusqlite::Transaction;

impl<P, W> crate::Core<P, W> {
    /// ReconcileRun (query/external_read). One registered Q can cause at most
    /// one external lookup; revoked/expired/no-path/ownership failures zero it.
    pub fn execution_reconcile_run(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReconcileRun,
        port: &mut dyn ReconcilePort,
    ) -> Result<ReconcileView, ApiError> {
        let now_ms = parse_now(now)?;
        let (lookup, read_id) = match register_query(&self.db, caller, now_ms, req, port)? {
            Query::Local(view) => return Ok(view),
            Query::Registered(request, read_id) => (request, read_id),
        };
        let observation = port.lookup(&lookup);

        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        // Lookup runs outside the transaction. Close Q even on revocation:
        // a new grant permits a fresh Q, never the old in-flight reply.
        store::request_finish(&tx, &req.request_id, &ok_outcome("run", &lookup.run_id))
            .map_err(db_err)?;
        let current = store::run(&tx, &lookup.run_id)
            .map_err(db_err)?
            .ok_or_else(|| unavailable("尝试记录丢失。"))?;
        let original = store::read_grant(&tx, &read_id).map_err(db_err)?;
        let authority = if original.is_some_and(|grant| !grant.revoked) {
            authorize_lookup(&tx, caller, &current, now_ms)
        } else {
            Err(withdrawn("本次核对读权已撤回，丢弃在途结果。"))
        };
        if let Err(err) = authority {
            tx.commit().map_err(db_err)?;
            return Err(err);
        }
        // The directed lookup belongs to one revision and one live stream.
        // Consume Q even if a concurrent receipt or replacement won the race.
        if current.revision != req.expected_revision
            || !stream_current(&tx, &current)?
            || store::target_version(&tx, &lookup.target_id)
                .map_err(db_err)?
                .as_deref()
                != Some(lookup.target_version.as_str())
        {
            tx.commit().map_err(db_err)?;
            return Ok(ReconcileView {
                run: run_to_public(&current),
                queried: true,
                replayed: false,
                reason: Some("核对期间尝试、目标版本或服务代次已变化，忽略在途结果。".into()),
            });
        }
        let updated = match observation {
            Some(obs) if obs.matches_run_id(&lookup.run_id) => {
                apply_observation(&tx, now, &obs)?.run
            }
            _ => None,
        };
        tx.commit().map_err(db_err)?;
        Ok(ReconcileView {
            run: updated.unwrap_or_else(|| run_to_public(&current)),
            queried: true,
            replayed: false,
            reason: None,
        })
    }
}

enum Query {
    Local(ReconcileView),
    Registered(ReconcileRequest, String),
}

/// A lookup can escape only after its pending request has committed.
fn register_query(
    db: &rusqlite::Connection,
    caller: &DispatchCaller,
    now_ms: i64,
    req: &ReconcileRun,
    port: &dyn ReconcilePort,
) -> Result<Query, ApiError> {
    require_perm(caller, "read")?;
    require_perm(caller, "external_read")?;
    if req.request_id.trim().is_empty() {
        return Err(invalid("requestId 必须非空。"));
    }
    let tx = begin(db)?;
    store::ensure(&tx).map_err(db_err)?;
    let run = store::run(&tx, &req.run_id)
        .map_err(db_err)?
        .ok_or_else(hidden)?;

    authorize_lookup(&tx, caller, &run, now_ms)?;
    let params = fingerprint(&serde_json::json!({
        "runId": req.run_id,
        "expectedRevision": req.expected_revision,
    }))?;
    match check_request(&tx, &req.request_id, "ReconcileRun", caller, &params)? {
        Dedup::Pending => return Err(uncertain("上次同标识核对中断，结果未知，禁止重复外调。")),
        Dedup::Replay(outcome) => {
            if replay_id(&outcome)? != run.id {
                return Err(request_mismatch());
            }
            tx.commit().map_err(db_err)?;
            return Ok(Query::Local(ReconcileView {
                run: run_to_public(&run),
                queried: false,
                replayed: true,
                reason: Some("重复核对标识只重读本地结果。".to_string()),
            }));
        }
        Dedup::None => {}
    }

    if !needs_lookup(&run, req.expected_revision)? {
        insert_request(
            &tx,
            &req.request_id,
            "ReconcileRun",
            caller,
            &params,
            &ok_outcome("run", &run.id),
        )?;
        tx.commit().map_err(db_err)?;
        return Ok(Query::Local(ReconcileView {
            run: run_to_public(&run),
            queried: false,
            replayed: false,
            reason: Some("已受理或终态不再核对受理。".to_string()),
        }));
    }

    let lookup = original_attempt(&tx, &run)?;
    if !port.supports_reconcile(&lookup) {
        tx.commit().map_err(db_err)?;
        return Ok(Query::Local(ReconcileView {
            run: run_to_public(&run),
            queried: false,
            replayed: false,
            reason: Some("适配器不能证明无副作用核对路径，零查询。".to_string()),
        }));
    }
    let read_id = store::read_grant_effective(
        &tx,
        &run.source_id,
        &run.account_id,
        &run.profile_id,
        now_ms,
    )
    .map_err(db_err)?
    .ok_or_else(hidden)?
    .id;
    insert_request(
        &tx,
        &req.request_id,
        "ReconcileRun",
        caller,
        &params,
        "pending",
    )?;
    tx.commit().map_err(db_err)?;

    Ok(Query::Registered(lookup, read_id))
}

fn needs_lookup(run: &store::RunRow, expected_revision: i64) -> Result<bool, ApiError> {
    if expected_revision != run.revision {
        return Err(stale("预期修订与当前尝试修订不符，零查询。"));
    }
    // Accepted or terminal attempts are never queried again.
    Ok(run.state == RUN_UNKNOWN)
}

/// Reconstruct only the original route, subject and frozen content.
fn original_attempt(
    tx: &Transaction<'_>,
    run: &store::RunRow,
) -> Result<ReconcileRequest, ApiError> {
    let scope = store::scope(tx, &run.scope_id)
        .map_err(db_err)?
        .ok_or_else(hidden)?;
    let current = store::target_version(tx, &scope.target_id).map_err(db_err)?;
    if current.as_deref() != Some(scope.target_version.as_str()) {
        return Err(stale("冻结目标版本已变化，零查询。"));
    }
    if !stream_current(tx, run)? {
        return Err(stale("连接或实例代次已变化，零查询。"));
    }
    if pending_reconcile(tx, "ReconcileRun", "runId", &run.id)? {
        return Err(uncertain("该尝试已有核对在途，合并或拒绝重复查询。"));
    }
    let lookup = ReconcileRequest {
        run_id: run.id.clone(),
        scope_id: scope.id.clone(),
        grant_id: run.grant_id.clone(),
        source_id: run.source_id.clone(),
        account_id: run.account_id.clone(),
        profile_id: run.profile_id.clone(),
        route_ref: run.route_ref.clone(),
        generation: run.generation,
        target_id: scope.target_id.clone(),
        target_version: scope.target_version.clone(),
        content_ref: scope.content_ref.clone(),
        origin_id: scope.origin_id.clone(),
    };
    Ok(lookup)
}
