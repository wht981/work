#[path = "swarm.rs"]
pub(super) mod swarm;

use super::{check_id, now_millis, principal_key};
use crate::coordination::store::{links, proposals};
use crate::coordination::{
    busy, clarify, conflict, db_err, hidden, init, invalid, not_permitted, stale, ActorContext,
    CoordResult, CoordinationDomain, ExecutionCoordinationPort, LinkStepRunPlan, StepRunLinkView,
    PROP_SELECTED,
};
use rusqlite::Connection;
use std::collections::HashSet;

impl LinkStepRunPlan {
    /// Execute the #70 bridge on this owned plan (no `Connection` reference).
    /// Uses only frozen fields validated during precheck; already-linked plans
    /// short-circuit without touching the bridge.
    pub fn apply_bridge(&self, exec: &mut dyn ExecutionCoordinationPort) -> CoordResult<()> {
        if self.already_linked {
            return Ok(());
        }
        if let Some(parent) = self.parent_run_id.as_deref() {
            exec.link_run_origin(&self.child_run_id, parent)?;
        }
        Ok(())
    }
}

impl CoordinationDomain<'_> {
    pub fn link_step_run_precheck(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        proposal_id: &str,
        step_id: &str,
        child_run_id: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<LinkStepRunPlan> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        init(db).map_err(db_err)?;
        check_id(proposal_id, "proposalId")?;
        check_id(step_id, "stepId")?;
        check_id(child_run_id, "childRunId")?;
        let prop_row = proposals::proposal(db, proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !self.proposal_readable(actor, &prop_row.prop) {
            return Err(hidden());
        }
        let step_row = proposals::step(db, step_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if step_row.step.proposal_id != proposal_id {
            return Err(clarify("步骤不属于该提议，拒绝跨提议关联 Run。"));
        }

        if let Some(existing) = links::step_run(db, child_run_id).map_err(db_err)? {
            if existing.proposal_id == proposal_id && existing.step_id == step_id {
                return Ok(LinkStepRunPlan {
                    proposal_id: proposal_id.to_string(),
                    step_id: step_id.to_string(),
                    child_run_id: child_run_id.to_string(),
                    parent_run_id: existing.parent_run_id,
                    already_linked: true,
                    principal_key: principal_key(actor),
                });
            }
            return Err(conflict(
                "该 childRunId 已关联其他提议或步骤，不能重复认领。",
            ));
        }

        if links::child_for_step(db, step_id)
            .map_err(db_err)?
            .is_some()
        {
            return Err(busy("该步骤已有子 Run，不能重复关联。"));
        }
        let claim = swarm::reservation(db, step_id)?;
        // An admitted attempt may have spent the last grant or outlived
        // the proposal. Recover that exact Run without authorizing new work.
        if claim.is_none() {
            if prop_row.prop.state != PROP_SELECTED {
                return Err(clarify("只有 selected 状态的提议步骤才能进入原尝试关联。"));
            }
            if now_ms >= prop_row.expires_ms || now_ms >= step_row.expires_ms {
                return Err(stale("提议或步骤已到期，禁止登记关联。"));
            }
            self.step_versions(actor, &prop_row.prop, &step_row, now_ms)?;

            for dep_step_id in &step_row.step.after {
                match self.facts.step_delivery(dep_step_id) {
                    Some(d) if d.verified && !d.version.trim().is_empty() => {}
                    _ => {
                        return Err(clarify(
                            "前置步骤尚无已核实交付版本（受理回执不等于产物），等待或重新预览。",
                        ));
                    }
                }
            }
        }

        let parent_run_id = match prop_row.prop.origin_kind.as_str() {
            "tool" => Some(
                self.facts
                    .origin_run_id(&prop_row.prop.origin_ref)
                    .ok_or_else(|| clarify("tool 提议缺可信发起 Run。"))?,
            ),
            "director" => {
                if claim.is_none() && self.role_snapshot_stale(db, &prop_row.prop, now_ms) {
                    return Err(stale("Director 角色或配置快照已失效，不能继续关联新 Run。"));
                }
                Some(
                    self.facts
                        .origin_run_id(&prop_row.prop.origin_ref)
                        .ok_or_else(|| clarify("director 提议缺可信 C0 发起 Run。"))?,
                )
            }
            "flow" | "local" => None,
            _ => return Err(invalid("未知 originKind。")),
        };

        let child = exec
            .run(child_run_id)
            .filter(|r| r.id == child_run_id)
            .ok_or_else(|| clarify("子 Run 尚未登记或无法核实。"))?;
        if child.parent_run_id.is_some() && child.parent_run_id != parent_run_id {
            return Err(clarify("子 Run 已绑定其他父 Run。"));
        }
        if let Some(reserved_step) = child.request_id.strip_prefix("swarm:") {
            if reserved_step != step_id && swarm::reservation(db, reserved_step)?.is_some() {
                return Err(conflict("该 Run 的原请求已占用其他步骤。"));
            }
        }
        if let Some(claim) = claim {
            if claim.principal != principal_key(actor)
                || actor.user_id != prop_row.prop.user_id
                || claim.selected.proposal_id != proposal_id
                || claim.parent() != parent_run_id.as_deref()
                || !claim.matches_child(&child)
            {
                return Err(clarify("Run 与步骤原占用不符，禁止接管。"));
            }
        }
        if let Some(parent) = parent_run_id.as_deref() {
            if parent == child_run_id {
                return Err(clarify("发起 Run 不能指向子尝试自身。"));
            }
            let mut visited = HashSet::new();
            let mut cursor = Some(parent.to_string());
            let mut hops = 0usize;
            while let Some(cur_id) = cursor {
                if cur_id == child_run_id {
                    return Err(clarify("直接发起关系将形成环，拒绝绑定。"));
                }
                if !visited.insert(cur_id.clone()) || hops >= 256 {
                    return Err(clarify("既有发起链存在环或超出可核实深度。"));
                }
                hops += 1;
                let run = exec
                    .run(&cur_id)
                    .filter(|r| r.id == cur_id)
                    .ok_or_else(|| clarify("发起链上的父 Run 不存在、无权读取或不可核实。"))?;
                cursor = run.parent_run_id;
            }
        }

        Ok(LinkStepRunPlan {
            proposal_id: proposal_id.to_string(),
            step_id: step_id.to_string(),
            child_run_id: child_run_id.to_string(),
            parent_run_id,
            already_linked: false,
            principal_key: principal_key(actor),
        })
    }

    pub fn link_step_run_commit(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        plan: &LinkStepRunPlan,
    ) -> CoordResult<StepRunLinkView> {
        now_millis(now)?;
        self.require_actor(actor, "write")?;
        if principal_key(actor) != plan.principal_key {
            return Err(not_permitted("提交主体与关联预检冻结主体不一致。"));
        }
        let tx = self.begin_tx(db)?;
        let step = proposals::step(&tx, &plan.step_id)
            .map_err(db_err)?
            .ok_or_else(|| clarify("commit 步骤不存在，拒绝写入步骤-Run 关联。"))?;
        if step.step.proposal_id != plan.proposal_id
            || proposals::proposal(&tx, &plan.proposal_id)
                .map_err(db_err)?
                .is_none()
        {
            return Err(clarify(
                "步骤与计划 proposal_id 不匹配或提议不存在，整笔回滚。",
            ));
        }
        if let Some(existing) = links::step_run(&tx, &plan.child_run_id).map_err(db_err)? {
            if existing.proposal_id != plan.proposal_id
                || existing.step_id != plan.step_id
                || existing.parent_run_id != plan.parent_run_id
            {
                return Err(conflict("并发写入了不同的步骤-Run 关联，整笔回滚。"));
            }
            tx.commit().map_err(db_err)?;
            return Ok(StepRunLinkView {
                proposal_id: existing.proposal_id,
                step_id: existing.step_id,
                child_run_id: existing.child_run_id,
                parent_run_id: existing.parent_run_id,
                replayed: true,
            });
        }
        if links::child_for_step(&tx, &plan.step_id)
            .map_err(db_err)?
            .is_some()
        {
            return Err(busy("另一子 Run 已占用此步骤。"));
        }
        links::step_run_insert(
            &tx,
            &links::StepRunRow {
                child_run_id: plan.child_run_id.clone(),
                proposal_id: plan.proposal_id.clone(),
                step_id: plan.step_id.clone(),
                parent_run_id: plan.parent_run_id.clone(),
            },
            now,
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(StepRunLinkView {
            proposal_id: plan.proposal_id.clone(),
            step_id: plan.step_id.clone(),
            child_run_id: plan.child_run_id.clone(),
            parent_run_id: plan.parent_run_id.clone(),
            replayed: plan.already_linked,
        })
    }

    pub fn link_step_run(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        proposal_id: &str,
        step_id: &str,
        child_run_id: &str,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<StepRunLinkView> {
        let plan =
            self.link_step_run_precheck(db, actor, now, proposal_id, step_id, child_run_id, exec)?;
        plan.apply_bridge(exec)?;
        self.link_step_run_commit(db, actor, now, &plan)
    }
}
