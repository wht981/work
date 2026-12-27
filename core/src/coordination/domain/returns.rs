use super::{
    check_id, check_nonnegative, check_plan_actor, decode_replay, dedup_put, fingerprint,
    now_millis, principal_key,
};
use crate::coordination::store::{journal, links, proposals, returns};
use crate::coordination::{
    clarify, conflict, db_err, hidden, init, ActorContext, CoordResult, CoordinationDomain,
    ExecutionCoordinationPort, ReturnOriginPlan, ReturnOriginReady, StepReturnView,
};
use handoff::api::execution::{ReturnToolResult, ToolReturn};
use rusqlite::{Connection, Transaction};

mod history;
mod target;
use self::target::Target;
pub(super) use history::verify_history;
const ACTION: &str = "CoordinationStepReturn";

pub(super) fn matches_record(row: &returns::ReturnRow, result: &ToolReturn) -> bool {
    row.return_id == result.id && Target::from(row).matches(result)
}

pub(super) fn refresh_result(db: &Connection, result: &mut ToolReturn) -> CoordResult<()> {
    let row = returns::return_by_id(db, &result.id)
        .map_err(db_err)?
        .ok_or_else(|| crate::coordination::uncertain("无法核实原交还记录，禁止自动重发。"))?;
    if !matches_record(&row, result) {
        return Err(clarify("交还重放目标与原记录不一致。"));
    }
    verify_history(db, &row)?;
    result.state = row.state;
    result.revision = row.revision;
    Ok(())
}

pub(super) fn advance_mirror(
    tx: &Transaction<'_>,
    current: &returns::ReturnRow,
    result: &ToolReturn,
) -> CoordResult<()> {
    if !matches_record(current, result) {
        return Err(clarify("提交时交还目标与原记录不一致。"));
    }
    verify_history(tx, current)?;
    if result.revision == current.revision && result.state != current.state {
        return Err(conflict("同一交还修订的状态冲突。"));
    }
    if result.revision > current.revision {
        returns::return_update_state(tx, &result.id, &result.state, result.revision)
            .map_err(db_err)?;
    }
    Ok(())
}

fn replay(
    db: &Connection,
    saved: journal::RequestRow,
    principal: &str,
    params: &str,
    step_id: &str,
    req: &ReturnToolResult,
    reason: &str,
) -> CoordResult<StepReturnView> {
    let mut view: StepReturnView = decode_replay(&saved, ACTION, principal, params, reason)?;
    if view.step_id != step_id || !Target::from(req).matches(&view.tool_return) {
        return Err(clarify("交还缓存的步骤或目标与请求不符。"));
    }
    view.replayed = true;
    refresh_result(db, &mut view.tool_return)?;
    Ok(view)
}

impl ReturnOriginReady {
    pub fn run_bridge(
        &self,
        actor: &ActorContext,
        now: &str,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<ToolReturn> {
        check_plan_actor(actor, &self.principal_key, "read")?;
        check_plan_actor(actor, &self.principal_key, "disclose")?;
        let req = &self.req;
        let waiting = exec
            .run(&req.run_id)
            .filter(|r| r.id == req.run_id)
            .ok_or_else(|| crate::coordination::uncertain("原工具 Run 不可核实，禁止补送。"))?;
        if waiting.state != "accepted" || waiting.revision != req.expected_revision {
            return Err(clarify(
                "原工具 Run 已结束、未知或版本变化，不能改投其他通道。",
            ));
        }
        let review = exec
            .run(&req.review_run_id)
            .filter(|r| r.id == req.review_run_id)
            .ok_or_else(|| crate::coordination::uncertain("无法核实原复核 Run。"))?;
        if review.parent_run_id.as_ref() != Some(&req.run_id)
            || review.state != "succeeded"
            || review.target_version != req.version
        {
            return Err(clarify("复核 Run、父项或版本不匹配。"));
        }
        // B2 alone verifies the actual waiting call, generation, disclosure
        // grant and single-use return slot in its write transaction.
        let tool_return = exec.return_tool_result(actor, now, req)?;
        if !Target::from(&self.req).matches(&tool_return) {
            return Err(clarify(
                "交还端口返回的五元组与预检冻结请求不一致，不登记本地关联。",
            ));
        }
        Ok(tool_return)
    }
}

impl CoordinationDomain<'_> {
    pub fn return_to_origin_precheck(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        step_id: &str,
        req: &ReturnToolResult,
    ) -> CoordResult<ReturnOriginPlan> {
        let _ = now_millis(now)?;
        self.require_actor(actor, "read")?;
        init(db).map_err(db_err)?;
        check_id(step_id, "stepId")?;
        for (label, v) in [
            ("requestId", &req.request_id),
            ("runId", &req.run_id),
            ("callId", &req.call_id),
            ("reviewRunId", &req.review_run_id),
            ("deliveryId", &req.delivery_id),
            ("version", &req.version),
        ] {
            check_id(v, label)?;
        }
        check_nonnegative(req.expected_revision, "expectedRevision")?;

        let step_row = proposals::step(db, step_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let prop = proposals::proposal(db, &step_row.step.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if prop.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &prop.prop.scope_ref)
        {
            return Err(hidden());
        }

        let params = fingerprint(&(step_id, req))?;
        if let Some(saved) = journal::request(db, &req.request_id).map_err(db_err)? {
            let view = replay(
                db,
                saved,
                &principal_key(actor),
                &params,
                step_id,
                req,
                "同一 requestId 已绑定其他交还参数或主体。",
            )?;
            return Ok(ReturnOriginPlan::Replay(view));
        }

        // F2: 原通道交还仅允许 tool/director 提议，且必须存在可核实原 Run、
        // 步骤已通过 link_step_run 绑定到 req.reviewRunId。
        if !matches!(prop.prop.origin_kind.as_str(), "tool" | "director") {
            return Err(clarify(
                "local/flow 提议无原工具等待通道，不走 ReturnToolResult 原通道交还。",
            ));
        }
        if self.facts.origin_run_id(&prop.prop.origin_ref).as_deref() != Some(req.run_id.as_str()) {
            return Err(clarify(
                "交还 runId 与该提议链可核实原等待 Run 不符（或 origin Run 映射缺失），未调用桥接。",
            ));
        }
        let linked = links::step_run(db, &req.review_run_id).map_err(db_err)?;
        match linked {
            Some(l)
                if l.step_id == step_row.step.id
                    && l.proposal_id == prop.prop.id
                    && l.parent_run_id.as_ref() == Some(&req.run_id) => {}
            _ => {
                return Err(clarify(
                    "reviewRunId 未经 link_step_run 绑定到该步骤，禁止交还错误复核 Run。",
                ));
            }
        }
        if let Some(claim) = super::link::swarm::reservation(db, step_id)? {
            let same_call = claim.origin.as_ref().is_some_and(|original| {
                original.run_id == req.run_id
                    && original.revision == req.expected_revision
                    && original.call_id.as_ref() == Some(&req.call_id)
            });
            // A frozen delivery manifest does not prove that the target
            // is still current. Historical replays returned above stay local.
            let current = self
                .facts
                .target_fact(actor, &step_row.step.target_ref)
                .is_some_and(|target| {
                    target.valid && target.version.as_ref() == Some(&req.version)
                });
            let verified = self.facts.step_delivery(step_id).is_some_and(|delivery| {
                delivery.verified
                    && delivery.delivery_id == req.delivery_id
                    && delivery.version == req.version
            });
            if !current || !verified {
                return Err(clarify("目标现版或该步骤的已核实交付不符。"));
            }
            if claim.principal != principal_key(actor)
                || !same_call
                || claim.selected.target_version != req.version
                || claim.selected.proposal_id != prop.prop.id
            {
                return Err(clarify("交还与最初占用的工具调用或版本不符。"));
            }
        }
        if !self
            .facts
            .return_scope_valid(&step_row.step.return_scope_ref)
            || !self
                .facts
                .return_scope_allows(&step_row.step.return_scope_ref, req)
        {
            return Err(clarify(
                "交还对象、原调用、渠道或版本超出步骤 returnScopeRef 范围，未发起交还。",
            ));
        }
        if self.facts.delivery_version(&req.delivery_id).as_deref() != Some(req.version.as_str()) {
            return Err(clarify("交还 version 与交付记录版本不一致。"));
        }
        if returns::return_by_step(db, step_id)
            .map_err(db_err)?
            .is_some()
            || returns::return_by_call(db, &req.run_id, &req.call_id)
                .map_err(db_err)?
                .is_some()
        {
            return Err(conflict("该原工具调用或步骤已有交还记录，拒绝重复交还。"));
        }

        Ok(ReturnOriginPlan::Ready(ReturnOriginReady {
            step_id: step_id.to_string(),
            proposal_id: prop.prop.id,
            params,
            req: req.clone(),
            principal_key: principal_key(actor),
        }))
    }

    pub fn return_to_origin_commit(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        ready: &ReturnOriginReady,
        tool_return: &ToolReturn,
    ) -> CoordResult<StepReturnView> {
        now_millis(now)?;
        check_plan_actor(actor, &ready.principal_key, "read")?;
        if !Target::from(&ready.req).matches(tool_return) {
            return Err(clarify(
                "交还结果五元组与预检冻结请求不一致，拒绝写入本地台账。",
            ));
        }
        if fingerprint(&(ready.step_id.as_str(), &ready.req))? != ready.params {
            return Err(conflict("交还计划内部参数指纹与预检不一致。"));
        }
        let tx = self.begin_tx(db)?;
        if let Some(saved) = journal::request(&tx, &ready.req.request_id).map_err(db_err)? {
            let view = replay(
                &tx,
                saved,
                &ready.principal_key,
                &ready.params,
                &ready.step_id,
                &ready.req,
                "并发写入了不同的交还去重记录，整笔回滚。",
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(view);
        }
        if let Some(existing) =
            returns::return_by_call(&tx, &ready.req.run_id, &ready.req.call_id).map_err(db_err)?
        {
            if existing.step_id != ready.step_id || existing.return_id != tool_return.id {
                return Err(conflict("本地交还位置已被其他记录占用，整笔回滚。"));
            }

            advance_mirror(&tx, &existing, tool_return)?;
        } else {
            returns::return_insert(
                &tx,
                &returns::ReturnRow {
                    step_id: ready.step_id.clone(),
                    return_id: tool_return.id.clone(),
                    proposal_id: ready.proposal_id.clone(),
                    run_id: ready.req.run_id.clone(),
                    call_id: ready.req.call_id.clone(),
                    review_run_id: ready.req.review_run_id.clone(),
                    delivery_id: ready.req.delivery_id.clone(),
                    version: ready.req.version.clone(),
                    state: tool_return.state.clone(),
                    revision: tool_return.revision,
                },
            )
            .map_err(db_err)?;
        }
        let result = StepReturnView {
            proposal_id: ready.proposal_id.clone(),
            step_id: ready.step_id.clone(),
            tool_return: tool_return.clone(),
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            ACTION,
            &ready.req.request_id,
            &ready.params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    pub fn return_to_origin(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        step_id: &str,
        req: &ReturnToolResult,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<StepReturnView> {
        let plan = self.return_to_origin_precheck(db, actor, now, step_id, req)?;
        let ready = match plan {
            ReturnOriginPlan::Replay(view) => return Ok(view),
            ReturnOriginPlan::Ready(r) => r,
        };
        let tr = ready.run_bridge(actor, now, exec)?;
        self.return_to_origin_commit(db, actor, now, &ready, &tr)
    }
}
