use super::returns::{advance_mirror, matches_record, refresh_result, verify_history};
use super::{
    check_id, check_nonnegative, check_plan_actor, decode_replay, dedup_put, fingerprint,
    now_millis, principal_key,
};
use crate::coordination::store::{journal, proposals, returns};
use crate::coordination::{
    clarify, conflict, db_err, hidden, init, ActorContext, CoordResult, CoordinationDomain,
    ExecutionCoordinationPort, ReconcileReturnPlan, ReconcileReturnQueryPlan, ReconcileReturnView,
    ReturnReconcileOutcome,
};
use handoff::api::execution::{ReconcileToolReturn, ToolReturn};
use rusqlite::Connection;

pub(super) const ACTION: &str = "CoordinationReconcileReturn";

fn replay(
    db: &Connection,
    saved: journal::RequestRow,
    principal: &str,
    params: &str,
    expected_id: &str,
    reason: &str,
) -> CoordResult<ReconcileReturnView> {
    let mut view: ReconcileReturnView = decode_replay(&saved, ACTION, principal, params, reason)?;
    if view.tool_return.id != expected_id {
        return Err(clarify("核对缓存的交还标识与请求不符。"));
    }
    view.replayed = true;
    view.queried = false;
    refresh_result(db, &mut view.tool_return)?;
    Ok(view)
}

impl ReconcileReturnQueryPlan {
    fn matches(&self, result: &ToolReturn) -> bool {
        result.id == self.req.return_id && matches_record(&self.original, result)
    }

    pub fn run_bridge(
        &self,
        actor: &ActorContext,
        now: &str,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<ReturnReconcileOutcome> {
        check_plan_actor(actor, &self.principal_key, "read")?;
        let outcome = exec.reconcile_tool_return(actor, now, &self.req)?;

        if !self.matches(&outcome.tool_return) {
            return Err(clarify("核对端口返回的交还目标与计划冻结目标不符。"));
        }
        Ok(outcome)
    }
}

impl CoordinationDomain<'_> {
    pub fn reconcile_tool_return_precheck(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ReconcileToolReturn,
    ) -> CoordResult<ReconcileReturnPlan> {
        let _ = now_millis(now)?;
        self.require_actor(actor, "read")?;
        init(db).map_err(db_err)?;
        check_id(&req.return_id, "returnId")?;
        check_id(&req.request_id, "requestId")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;

        let rec = returns::return_by_id(db, &req.return_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let prop = proposals::proposal(db, &rec.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if prop.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &prop.prop.scope_ref)
        {
            return Err(hidden());
        }

        let params = fingerprint(req)?;
        if let Some(saved) = journal::request(db, &req.request_id).map_err(db_err)? {
            let view = replay(
                db,
                saved,
                &principal_key(actor),
                &params,
                &req.return_id,
                "同一核对 requestId 已绑定其他参数或主体。",
            )?;
            return Ok(ReconcileReturnPlan::Replay(view));
        }

        verify_history(db, &rec)?;
        Ok(ReconcileReturnPlan::Query(ReconcileReturnQueryPlan {
            original: Box::new(rec),
            params,
            req: req.clone(),
            principal_key: principal_key(actor),
        }))
    }

    pub fn reconcile_tool_return_commit(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        plan: &ReconcileReturnQueryPlan,
        outcome: &ReturnReconcileOutcome,
    ) -> CoordResult<ReconcileReturnView> {
        now_millis(now)?;
        check_plan_actor(actor, &plan.principal_key, "read")?;
        let tr = &outcome.tool_return;

        if !plan.matches(tr) {
            return Err(clarify(
                "核对结果目标与预检冻结的交还标识或目标不一致，拒绝写入。",
            ));
        }
        if fingerprint(&plan.req)? != plan.params {
            return Err(conflict("核对计划内部参数指纹与预检不一致。"));
        }
        let tx = self.begin_tx(db)?;
        if let Some(saved) = journal::request(&tx, &plan.req.request_id).map_err(db_err)? {
            let view = replay(
                &tx,
                saved,
                &plan.principal_key,
                &plan.params,
                &plan.req.return_id,
                "并发写入了不同的核对去重记录，整笔回滚。",
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(view);
        }
        let local = returns::return_by_id(&tx, &tr.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if local.step_id != plan.original.step_id || local.proposal_id != plan.original.proposal_id
        {
            return Err(clarify("核对期间原交还归属已变化。"));
        }
        advance_mirror(&tx, &local, tr)?;
        let view = ReconcileReturnView {
            tool_return: tr.clone(),
            queried: outcome.queried,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            ACTION,
            &plan.req.request_id,
            &plan.params,
            &view,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(view)
    }

    pub fn reconcile_tool_return(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ReconcileToolReturn,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<ReconcileReturnView> {
        let plan = self.reconcile_tool_return_precheck(db, actor, now, req)?;
        let query = match plan {
            ReconcileReturnPlan::Replay(view) => return Ok(view),
            ReconcileReturnPlan::Query(q) => q,
        };
        let outcome = query.run_bridge(actor, now, exec)?;
        self.reconcile_tool_return_commit(db, actor, now, &query, &outcome)
    }
}
