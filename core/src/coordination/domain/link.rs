#[path = "swarm.rs"]
pub(super) mod swarm;

use super::{
    check_id, fingerprint, now_millis, principal_key,
    selection::{confirmed_versions, StepVersions},
};
use crate::coordination::store::{links, proposals};
use crate::coordination::{
    busy, clarify, conflict, db_err, hidden, init, invalid, not_permitted, stale, ActorContext,
    CoordResult, CoordinationDomain, ExecutionCoordinationPort, LinkStepRunPlan, StepRunLinkView,
    PROP_SELECTED,
};
use rusqlite::Connection;
use std::collections::HashSet;

// The plan's private principal key scopes the actor to the exact authority
// seen before the bridge. It lives only in this owned plan, never in storage.
#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
enum LinkAdmission {
    Replay,
    Selected {
        revision: i64,
        confirmation_id: String,
        versions: StepVersions,
        dependencies: Vec<Dependency>,
    },
    Reserved(Box<swarm::Claim>),
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
struct Dependency {
    step_id: String,
    delivery_id: String,
    version: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct LinkProof {
    principal: String,
    admission: LinkAdmission,
    child_request: Option<String>,
}

impl LinkAdmission {
    fn key(self, actor: &ActorContext, child_request: Option<String>) -> CoordResult<String> {
        fingerprint(&LinkProof {
            principal: principal_key(actor),
            admission: self,
            child_request,
        })
    }

    // The namespace belongs to reservations even before the first journal
    // entry appears. An unbound request cannot be treated as a legacy Run.
    fn check_request(&self, request: &str) -> CoordResult<()> {
        match self {
            Self::Selected { .. } if !request.starts_with("swarm:") => Ok(()),
            Self::Reserved(claim) if claim.submit.request_id == request => Ok(()),
            _ => Err(conflict("该 Run 请求不属于此步骤的原预留。")),
        }
    }
}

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
                    principal_key: LinkAdmission::Replay.key(actor, None)?,
                });
            }
            return Err(conflict(
                "该 childRunId 已关联其他提议或步骤，不能重复认领。",
            ));
        }

        let (admission, parent_run_id) =
            self.link_admission(db, actor, now_ms, &prop_row, &step_row)?;
        let child = exec
            .run(child_run_id)
            .filter(|r| r.id == child_run_id)
            .ok_or_else(|| clarify("子 Run 尚未登记或无法核实。"))?;
        if child.parent_run_id.is_some() && child.parent_run_id != parent_run_id {
            return Err(clarify("子 Run 已绑定其他父 Run。"));
        }
        admission.check_request(&child.request_id)?;
        match &admission {
            LinkAdmission::Selected { versions, .. } if child.target_version != versions.target => {
                return Err(stale("子 Run 的目标版本与选择时不符。"));
            }
            LinkAdmission::Reserved(claim) if !claim.matches_child(&child) => {
                return Err(clarify("Run 与步骤原占用不符，禁止接管。"));
            }
            _ => {}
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
            principal_key: admission.key(actor, Some(child.request_id))?,
        })
    }

    // Both sides of the bridge use the same precedence. The caller has
    // already handled an exact replay. Only a pending reservation can recover
    // its own Run after expiry or consumption of the last grant.
    fn link_admission(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now_ms: i64,
        prop_row: &proposals::PropRow,
        step_row: &proposals::StepRow,
    ) -> CoordResult<(LinkAdmission, Option<String>)> {
        let prop = &prop_row.prop;
        let step = &step_row.step;
        let occupied = links::child_for_step(db, &step.id)
            .map_err(db_err)?
            .is_some();
        let pending = if occupied {
            None
        } else {
            swarm::reservation(db, &step.id)?
        };
        let admission = if let Some(claim) = pending {
            if claim.principal != principal_key(actor)
                || actor.user_id != prop.user_id
                || claim.selected.proposal_id != prop.id
            {
                return Err(clarify("占用的主体或提议不符，禁止接管。"));
            }
            LinkAdmission::Reserved(Box::new(claim))
        } else {
            if prop.state != PROP_SELECTED {
                return Err(clarify("只有 selected 状态的提议步骤才能进入原尝试关联。"));
            }
            if now_ms >= prop_row.expires_ms || now_ms >= step_row.expires_ms {
                return Err(stale("提议或步骤已到期，禁止登记关联。"));
            }
            if prop.origin_kind == "director" && self.role_snapshot_stale(db, prop, now_ms) {
                return Err(stale("Director 角色或配置快照已失效，不能继续关联新 Run。"));
            }
            if occupied {
                return Err(busy("该步骤已有子 Run，不能重复关联。"));
            }
            let confirmation_id = links::selection_request(db, &principal_key(actor), &prop.id)
                .map_err(db_err)?
                .ok_or_else(|| stale("选择回执缺失或不唯一，不能新增关联。"))?;
            let versions = confirmed_versions(db, actor, prop, &step.id, &confirmation_id)?;
            if self.step_versions(actor, prop, step_row, now_ms)? != versions {
                return Err(stale("当前目标或输入版本已偏离原选择。"));
            }
            LinkAdmission::Selected {
                revision: prop.revision,
                confirmation_id,
                versions,
                dependencies: self.link_dependencies(&step.after)?,
            }
        };

        let parent_run_id = match prop.origin_kind.as_str() {
            "tool" => Some(
                self.facts
                    .origin_run_id(&prop.origin_ref)
                    .ok_or_else(|| clarify("tool 提议缺可信发起 Run。"))?,
            ),
            "director" => Some(
                self.facts
                    .origin_run_id(&prop.origin_ref)
                    .ok_or_else(|| clarify("director 提议缺可信 C0 发起 Run。"))?,
            ),
            "flow" | "local" => None,
            _ => return Err(invalid("未知 originKind。")),
        };

        if let LinkAdmission::Reserved(claim) = &admission {
            if claim.parent() != parent_run_id.as_deref() {
                return Err(clarify("父 Run 与步骤原占用不符，禁止接管。"));
            }
        }
        Ok((admission, parent_run_id))
    }

    // Legacy links only consume the supplied delivery facts. Graph
    // readiness for a reserved attempt still belongs to the task domain.
    fn link_dependencies(&self, after: &[String]) -> CoordResult<Vec<Dependency>> {
        after
            .iter()
            .map(|step_id| {
                let fact = self
                    .facts
                    .step_delivery(step_id)
                    .filter(|d| {
                        d.verified
                            && !d.delivery_id.trim().is_empty()
                            && !d.version.trim().is_empty()
                    })
                    .ok_or_else(|| clarify("前置步骤缺少已核实的交付标识或版本，请重新预览。"))?;
                Ok(Dependency {
                    step_id: step_id.clone(),
                    delivery_id: fact.delivery_id,
                    version: fact.version,
                })
            })
            .collect()
    }

    pub fn link_step_run_commit(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        plan: &LinkStepRunPlan,
    ) -> CoordResult<StepRunLinkView> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        let proof: LinkProof = serde_json::from_str(&plan.principal_key)
            .map_err(|_| clarify("关联预检凭据无效，请重新预检。"))?;
        if principal_key(actor) != proof.principal {
            return Err(not_permitted("提交主体与关联预检冻结主体不一致。"));
        }
        let tx = self.begin_tx(db)?;
        let step = proposals::step(&tx, &plan.step_id)
            .map_err(db_err)?
            .ok_or_else(|| clarify("commit 步骤不存在，拒绝写入步骤-Run 关联。"))?;
        let proposal = proposals::proposal(&tx, &plan.proposal_id)
            .map_err(db_err)?
            .ok_or_else(|| clarify("commit 提议不存在，拒绝写入步骤-Run 关联。"))?;
        if step.step.proposal_id != plan.proposal_id {
            return Err(clarify("步骤与计划 proposal_id 不匹配，整笔回滚。"));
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
        if plan.already_linked {
            return Err(stale("原步骤关联不再存在，不能以重放重建。"));
        }
        if !self.proposal_readable(actor, &proposal.prop) {
            return Err(hidden());
        }
        let (current, parent) = self.link_admission(&tx, actor, now_ms, &proposal, &step)?;
        if proof.admission != current || parent != plan.parent_run_id {
            return Err(stale("步骤版本、预留或父 Run 已变化，拒绝旧计划。"));
        }
        let request = proof
            .child_request
            .as_deref()
            .ok_or_else(|| clarify("预检未绑定子 Run 的原请求，禁止新增关联。"))?;
        current.check_request(request)?;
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
            replayed: false,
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
