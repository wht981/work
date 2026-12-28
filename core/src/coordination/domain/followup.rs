use super::{check_id, dedup_check, dedup_put, fingerprint, now_millis, Dedup};
use crate::coordination::store::{links, proposals, returns};
use crate::coordination::{
    clarify, conflict, db_err, hidden, init, invalid, not_permitted, uncertain, ActorContext,
    CoordResult, CoordinationDomain, ExecutionCoordinationPort, FollowupAssessment,
    ProposeCoordinationResult,
};
use crate::delivery::{ReviewChecklist, ReviewKey, ReviewState};
use handoff::api::coordination::ProposeCoordination;
use rusqlite::Connection;
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

/// Local suggestions only. Seen keys belong to the caller's current archive.
/// There is no reminder journal, proposal creation or external notification here.
#[derive(Default, Debug)]
pub struct ReviewFollowups<'a> {
    pub review_requests: Vec<&'a ReviewKey>,
    pub rework: Vec<&'a ReviewKey>,
    pub awaiting_owner: Vec<&'a ReviewKey>,
    pub recheck_tasks: BTreeSet<&'a str>,
    pub reminders: BTreeSet<(ReviewState, ReviewKey)>,
}

impl CoordinationDomain<'_> {
    /// Consume a fresh delivery snapshot. This does not authorize a run or
    /// stand in for evaluate_followup, a tool return, or an owner decision.
    pub fn review_followups<'a>(
        checklist: &'a ReviewChecklist,
        seen: &BTreeSet<(ReviewState, ReviewKey)>,
    ) -> ReviewFollowups<'a> {
        let mut plan = ReviewFollowups {
            recheck_tasks: checklist.recheck_tasks().collect(),
            ..ReviewFollowups::default()
        };
        for (key, state) in checklist.items() {
            match state {
                ReviewState::NeedsEvidence | ReviewState::NeedsReviewer => continue,
                ReviewState::NeedsReview => plan.review_requests.push(key),
                ReviewState::ChangesRequested => plan.rework.push(key),
                ReviewState::AwaitingOwner => plan.awaiting_owner.push(key),
            }
            let reminder = (state, key.clone());
            if !seen.contains(&reminder) {
                plan.reminders.insert(reminder);
            }
        }
        plan
    }

    fn followup_precheck(
        &self,
        db: &Connection,
        actor: &ActorContext,
        _now_ms: i64,
        source_step_id: &str,
        delivery_id: &str,
        version: &str,
        trigger_kind: &str,
        trigger_ref: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<FollowupAssessment> {
        let base = |allowed: bool, reason: &str| FollowupAssessment {
            allowed,
            already_started: false,
            unknown_blocked: false,
            takeover_allowed: false,
            needs_new_run: false,
            parent_run_id: None,
            reason: reason.to_string(),
        };
        if trigger_ref.trim().is_empty() {
            return Ok(base(false, "触发依据标识为空"));
        }
        if let Some((d_id, ver, _)) = links::followup(db, trigger_ref).map_err(db_err)? {
            if d_id == delivery_id && ver == version {
                let mut a = base(false, "同一规则/用户触发已登记，重放只返回原提议");
                a.already_started = true;
                return Ok(a);
            }
            return Ok(base(false, "同一触发标识不得更换版本或交付复用"));
        }

        match trigger_kind {
            "user" => {
                if actor.actor_kind != "user" {
                    return Ok(base(false, "另起分析须本人显式操作，模型或规则不能代签"));
                }
            }
            "rule" => {
                if !self
                    .facts
                    .rule_authorized(trigger_ref, delivery_id, version)
                {
                    return Ok(base(false, "规则未获该交付版本的分析授权"));
                }
            }
            _ => return Ok(base(false, "triggerKind 只能是 user 或 rule")),
        }

        let ret_rec = returns::return_by_step(db, source_step_id).map_err(db_err)?;
        if let Some(ret) = &ret_rec {
            if super::returns::verify_history(db, ret).is_err() {
                let mut a = base(false, "历史交还凭据不足，禁止接管或补发");
                a.unknown_blocked = true;
                return Ok(a);
            }
            if ret.state == "unknown" {
                let mut a = base(false, "交还结果未知，只核对原交还，禁止补送或另派分析");
                a.unknown_blocked = true;
                return Ok(a);
            }
            if ret.state == "received" {
                return Ok(base(false, "原工具已收到报告，禁止重复交还或补送分析"));
            }
        }

        let wait_run_id = ret_rec.map(|r| r.run_id).or_else(|| {
            let step_prop_id = proposals::step(db, source_step_id)
                .ok()
                .flatten()
                .map(|s| s.step.proposal_id)?;
            proposals::proposal(db, &step_prop_id)
                .ok()
                .flatten()
                .and_then(|p| self.facts.origin_run_id(&p.prop.origin_ref))
        });
        let src_step_row = proposals::step(db, source_step_id).map_err(db_err)?;
        let src_origin_kind = match src_step_row {
            Some(s) => proposals::proposal(db, &s.step.proposal_id)
                .map_err(db_err)?
                .map(|p| p.prop.origin_kind),
            None => None,
        };
        if matches!(src_origin_kind.as_deref(), Some("tool" | "director")) && wait_run_id.is_none()
        {
            let mut a = base(
                false,
                "tool/director 提议缺可核实 origin Run 映射，原调用状态不可核实，禁止另派分析",
            );
            a.unknown_blocked = true;
            return Ok(a);
        }
        if let Some(wid) = wait_run_id {
            // F3: 读不到 Run（不存在/无权限/读取出错）按不可核实 fail-closed。
            let Some(run) = exec.run(&wid) else {
                let mut a = base(
                    false,
                    "原执行尝试 Run 不存在或当前无权/无法读取，不可核实，禁止接管或另派分析",
                );
                a.unknown_blocked = true;
                return Ok(a);
            };
            if run.state == "unknown" {
                let mut a = base(
                    false,
                    "原执行尝试结果未知，未获本人接管裁定前禁止接管或改派",
                );
                a.unknown_blocked = true;
                return Ok(a);
            }
            if run.state == "accepted"
                && returns::return_by_step(db, source_step_id)
                    .map_err(db_err)?
                    .is_none()
            {
                return Ok(base(
                    false,
                    "原工具调用仍在等待受理中的结果，优先原通道交还",
                ));
            }
        }

        if self.facts.delivery_version(delivery_id).as_deref() != Some(version) {
            return Ok(base(false, "指定报告交付版本不匹配"));
        }

        let mut ok = base(
            true,
            "原调用已结束且未交还，具备显式授权，只可另起新运行提议",
        );
        ok.needs_new_run = true;
        ok.parent_run_id = None;
        Ok(ok)
    }

    pub fn evaluate_followup(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        source_step_id: &str,
        delivery_id: &str,
        version: &str,
        trigger_kind: &str,
        trigger_ref: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<FollowupAssessment> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "read")?;
        init(db).map_err(db_err)?;
        check_id(source_step_id, "sourceStepId")?;
        check_id(delivery_id, "deliveryId")?;
        check_id(version, "version")?;
        check_id(trigger_ref, "triggerRef")?;
        let step = proposals::step(db, source_step_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let prop = proposals::proposal(db, &step.step.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if prop.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &prop.prop.scope_ref)
        {
            return Err(hidden());
        }
        self.followup_precheck(
            db,
            actor,
            now_ms,
            source_step_id,
            delivery_id,
            version,
            trigger_kind,
            trigger_ref,
            exec,
        )
    }

    pub fn propose_followup_analysis(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ProposeCoordination,
        trigger_kind: &str,
        trigger_ref: &str,
        delivery_id: &str,
        version: &str,
        source_step_id: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<ProposeCoordinationResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        init(db).map_err(db_err)?;
        if trigger_kind == "user" && actor.actor_kind != "user" {
            return Err(not_permitted("user 触发的接续提议必须本人显式操作。"));
        }
        check_id(source_step_id, "sourceStepId")?;
        check_id(trigger_ref, "triggerRef")?;
        let step = proposals::step(db, source_step_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let src_prop = proposals::proposal(db, &step.step.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if src_prop.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &src_prop.prop.scope_ref)
        {
            return Err(hidden());
        }

        if let Some((d_id, ver, prop_id)) = links::followup(db, trigger_ref).map_err(db_err)? {
            if d_id != delivery_id || ver != version {
                return Err(conflict("同一规则触发号不得换版本或交付补送分析。"));
            }
            let existing = proposals::proposal(db, &prop_id)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            if !self.proposal_readable(actor, &existing.prop) {
                return Err(hidden());
            }
            let steps = proposals::steps_for_proposal(db, &prop_id)
                .map_err(db_err)?
                .into_iter()
                .map(|s| s.step)
                .collect();
            return Ok(ProposeCoordinationResult {
                proposal: existing.prop,
                steps,
                replayed: true,
            });
        }

        let assess = self.followup_precheck(
            db,
            actor,
            now_ms,
            source_step_id,
            delivery_id,
            version,
            trigger_kind,
            trigger_ref,
            exec,
        )?;
        if !assess.allowed {
            if assess.unknown_blocked {
                return Err(uncertain(&assess.reason));
            }
            return Err(clarify(&assess.reason));
        }

        let draft = self
            .facts
            .proposal_draft(&req.draft_ref)
            .ok_or_else(|| clarify("draftRef 不存在或不可解析。"))?;
        if !self.facts.can_write_scope(actor, &draft.scope_ref) {
            return Err(hidden());
        }
        match trigger_kind {
            "rule" => {
                if draft.origin_kind != "flow" || draft.origin_ref != trigger_ref {
                    return Err(invalid(
                        "规则触发的接续提议须 originKind=flow 且 originRef 绑定规则触发标识。",
                    ));
                }
            }
            "user" => {
                if draft.origin_kind != "local" {
                    return Err(invalid("本人显式触发的接续提议须 originKind=local。"));
                }
            }
            _ => return Err(invalid("triggerKind 只能是 user 或 rule。")),
        }

        let params = fingerprint(&(
            req,
            &draft,
            trigger_kind,
            trigger_ref,
            delivery_id,
            version,
            source_step_id,
        ))?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<ProposeCoordinationResult>(
            &tx,
            actor,
            "ProposeCoordination",
            &req.request_id,
            &params,
        )? {
            Dedup::Replay(mut r) => {
                r.replayed = true;
                tx.commit().map_err(db_err)?;
                return Ok(r);
            }
            Dedup::None => {}
        }
        if links::followup(&tx, trigger_ref).map_err(db_err)?.is_some() {
            return Err(conflict("并发触发已登记同一规则接续。"));
        }
        let validated = self.validate_proposal_draft(&tx, actor, &draft, now_ms)?;
        let result = self.insert_new_proposal_tx(&tx, req, &draft, &validated, now, now_ms)?;
        links::followup_insert(&tx, trigger_ref, delivery_id, version, &result.proposal.id)
            .map_err(db_err)?;
        dedup_put(
            &tx,
            actor,
            "ProposeCoordination",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}
