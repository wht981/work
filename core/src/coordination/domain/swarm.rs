//! Admission is a local decision, not a second execution authority. Only the
//! first reservation yields a SubmitRun. Recovery reads the original attempt.
//! D1 supplies trusted facts, never a caller-provided graph or permission flag.
use super::super::{check_id, check_nonnegative, dedup_put, fingerprint, now_millis};
use crate::coordination::store::{bots, journal, links, proposals};
use crate::coordination::{
    busy, clarify, conflict, db_err, hidden, not_permitted, stale, uncertain, ActorContext,
    CoordResult, CoordinationDomain, ExecutionCoordinationPort, BOT_ENABLED, PROP_SELECTED,
};
use handoff::api::coordination::{CoordinationProposal, CoordinationStep};
use handoff::api::execution::{ExecutionGrant, ExecutionScope, Run, SubmitRun};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

#[path = "swarm/occupancy.rs"]
mod occupancy;
#[cfg(test)]
#[path = "swarm/tests.rs"]
mod tests;

const RESERVE: &str = "ReserveSwarmStep";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Selection {
    pub confirmation_id: String,
    pub proposal_id: String,
    pub proposal_revision: i64,
    pub step_id: String,
    pub graph_revision: i64,
    pub task_id: String,
    pub target_version: String,
    pub input_versions: Vec<(String, String)>,
}

pub(crate) struct Worker {
    pub bot_id: String,
    pub config_version: i64,
    pub capability_revision: i64,
    pub session_id: String,
    pub scope_id: String,
    pub scope_revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Origin {
    pub run_id: String,
    pub revision: i64,
    pub call_id: Option<String>,
}

/// Current C2 ready item, B4 candidates in preference order and original
/// tool binding. Absence means blocked. The limit applies to this proposal.
pub(crate) struct Ready {
    pub selected: Selection,
    pub parallelism: usize,
    pub origin: Option<Origin>,
    pub candidates: Vec<Worker>,
}

pub(crate) trait SwarmFacts {
    fn ready(&self, actor: &ActorContext, step_id: &str) -> Option<Ready>;

    /// Local evidence only. Must cover this exact selected input, configured
    /// worker, environment and fresh session. B2 still validates and spends.
    fn authority(
        &self,
        actor: &ActorContext,
        step: &Selection,
        worker: &Worker,
    ) -> Option<(ExecutionScope, ExecutionGrant)>;
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Claim {
    pub selected: Selection,
    pub bot_id: String,
    pub config_version: i64,
    pub capability_revision: i64,
    pub chat_id: String,
    pub session_id: String,
    pub origin: Option<Origin>,
    pub grant_id: String,
    pub principal: String,
    pub actor_id: String,
    pub origin_id: String,
    pub submit: SubmitRun,
}

impl Claim {
    pub(super) fn parent(&self) -> Option<&str> {
        self.origin.as_ref().map(|o| o.run_id.as_str())
    }

    pub(super) fn matches_child(&self, run: &Run) -> bool {
        run.actor_id == self.actor_id
            && run.origin_id == self.origin_id
            && run.request_id == self.submit.request_id
            && run.scope_id == self.submit.scope_id
            && run.grant_id == self.grant_id
            && run.bot_id.as_ref() == Some(&self.bot_id)
            && run.chat_id.as_ref() == Some(&self.chat_id)
            && run.session_id.as_ref() == Some(&self.session_id)
            && run.target_version == self.selected.target_version
    }
}

impl CoordinationDomain<'_> {
    /// This internal seam has no sender. The caller may hand the single
    /// successful result to B2 only. A dropped result stays occupied.
    pub(crate) fn reserve_swarm_step(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        requested: &Selection,
        facts: &dyn SwarmFacts,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<Claim> {
        let ms = now_millis(now)?;
        self.require_human(actor, "write")?;
        if !actor.has("read") || !actor.has("execute") {
            return Err(hidden());
        }
        check_id(&requested.step_id, "stepId")?;
        check_id(&requested.confirmation_id, "confirmationId")?;
        check_id(&requested.task_id, "taskId")?;
        check_nonnegative(requested.graph_revision, "graphRevision")?;
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(db_err)?;
        let (proposal, row, ready) = self.selected_for_swarm(&tx, actor, requested, facts, ms)?;
        let p = &proposal.prop;
        let chat = p
            .chat_id
            .as_ref()
            .filter(|id| self.facts.object_visible(actor, "Chat", id))
            .ok_or_else(hidden)?;
        let parent = self.swarm_parent(actor, p, &ready, chat, exec)?;
        let occupied = occupancy::check(&tx, &ready, exec)?;
        for candidate in &ready.candidates {
            if occupied.contains(candidate)
                || parent.as_ref().and_then(|r| r.session_id.as_ref())
                    == Some(&candidate.session_id)
            {
                continue;
            }
            if !self.eligible(&tx, actor, candidate)? {
                continue;
            }
            let Some((scope, grant)) = facts.authority(actor, requested, candidate) else {
                continue;
            };
            if !authorized(
                actor,
                &row.step,
                &ready.selected,
                candidate,
                &scope,
                &grant,
                ms,
            ) {
                continue;
            }
            occupied.check_grant(&grant.id)?;
            let claim = Claim {
                selected: requested.clone(),
                bot_id: candidate.bot_id.clone(),
                config_version: candidate.config_version,
                capability_revision: candidate.capability_revision,
                chat_id: chat.clone(),
                session_id: candidate.session_id.clone(),
                origin: ready.origin,
                grant_id: grant.id,
                principal: super::super::principal_key(actor),
                actor_id: scope.actor_id,
                origin_id: scope.origin_id,
                submit: SubmitRun {
                    request_id: request_id(&requested.step_id),
                    scope_id: scope.id,
                    expected_revision: scope.revision,
                },
            };
            dedup_put(
                &tx,
                actor,
                RESERVE,
                &claim.submit.request_id,
                &fingerprint(requested)?,
                &claim,
                now,
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(claim);
        }
        Err(not_permitted("无空闲且获准的执行者。"))
    }

    fn selected_for_swarm(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        requested: &Selection,
        facts: &dyn SwarmFacts,
        ms: i64,
    ) -> CoordResult<(proposals::PropRow, proposals::StepRow, Ready)> {
        let proposal = proposals::proposal(tx, &requested.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let p = &proposal.prop;
        if actor.user_id != p.user_id
            || !self.proposal_readable(actor, p)
            || !self.facts.can_write_scope(actor, &p.scope_ref)
        {
            return Err(hidden());
        }
        if p.state != PROP_SELECTED
            || p.revision != requested.proposal_revision
            || ms >= proposal.expires_ms
            || self.role_snapshot_stale(tx, p, ms)
        {
            return Err(stale("需要当前已选且角色有效的提案。"));
        }
        let row = proposals::step(tx, &requested.step_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if row.step.proposal_id != p.id
            || !p.step_ids.contains(&requested.step_id)
            || p.task_id.as_ref() != Some(&requested.task_id)
            || !self.facts.object_visible(actor, "Task", &requested.task_id)
        {
            return Err(clarify("步骤或父任务与已选提案不符。"));
        }
        let ready = facts
            .ready(actor, &requested.step_id)
            .ok_or_else(|| clarify("任务图未确认此步骤就绪。"))?;
        if ready.selected != *requested {
            return Err(stale("任务图、提案或输入版本已变化。"));
        }
        let confirmed = super::super::selection::confirmed_versions(
            tx,
            actor,
            p,
            &requested.step_id,
            &requested.confirmation_id,
        )?;
        if self.step_versions(actor, p, &row, ms)? != confirmed
            || confirmed.target != requested.target_version
            || confirmed.inputs != requested.input_versions
        {
            return Err(stale("当前目标或输入版本与确认项不符。"));
        }
        Ok((proposal, row, ready))
    }

    fn eligible(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        worker: &Worker,
    ) -> CoordResult<bool> {
        check_id(&worker.session_id, "sessionId")?;
        if !self.facts.can_read_bot_config(actor, &worker.bot_id) {
            return Ok(false);
        }
        Ok(bots::bot(tx, &worker.bot_id)
            .map_err(db_err)?
            .is_some_and(|row| {
                row.bot.state == BOT_ENABLED && row.bot.config_version == worker.config_version
            }))
    }

    fn swarm_parent(
        &self,
        actor: &ActorContext,
        p: &CoordinationProposal,
        ready: &Ready,
        chat: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<Option<Run>> {
        if !self
            .facts
            .verify_origin(actor, &p.origin_kind, &p.origin_ref, p.bot_id.as_deref())
        {
            return Err(hidden());
        }
        match (&ready.origin, p.origin_kind.as_str()) {
            (None, "local" | "flow") => Ok(None),
            (Some(origin), "tool" | "director") => {
                if self.facts.origin_run_id(&p.origin_ref).as_ref() != Some(&origin.run_id)
                    || (p.origin_kind == "tool") != origin.call_id.is_some()
                {
                    return Err(clarify("父 Run 或工具调用不匹配。"));
                }
                if let Some(call) = &origin.call_id {
                    check_id(call, "callId")?;
                }
                let parent = exec
                    .run(&origin.run_id)
                    .ok_or_else(|| uncertain("父 Run 不可核实。"))?;
                if parent.id != origin.run_id
                    || parent.revision != origin.revision
                    || parent.state != "accepted"
                    || parent.chat_id.as_deref() != Some(chat)
                    || parent
                        .session_id
                        .as_deref()
                        .is_none_or(|s| s.trim().is_empty())
                {
                    return Err(stale("原 Chat、Session 或发起 Run 已失效。"));
                }
                Ok(Some(parent))
            }
            _ => Err(clarify("提案与发起方不符。")),
        }
    }
}

fn authorized(
    actor: &ActorContext,
    step: &CoordinationStep,
    selected: &Selection,
    worker: &Worker,
    scope: &ExecutionScope,
    grant: &ExecutionGrant,
    now: i64,
) -> bool {
    scope.id == worker.scope_id
        && scope.revision == worker.scope_revision
        && scope.actor_id == actor.user_id
        && scope.account_id == actor.account_id
        && scope.profile_id == actor.profile_id
        && scope.target_id == step.target_ref
        && scope.target_version == selected.target_version
        && scope.limits_ref == step.limit_ref
        && scope.capability_revision == worker.capability_revision
        && !scope.id.trim().is_empty()
        && grant.scope_id == scope.id
        && grant.scope_revision == scope.revision
        && !grant.id.trim().is_empty()
        && grant.permission == "execute"
        && !grant.revoked
        && grant.spent_by.is_none()
        && now_millis(&grant.expires_at).is_ok_and(|t| t > now)
        && now_millis(&scope.expires_at).is_ok_and(|t| t > now)
}

fn request_id(step: &str) -> String {
    format!("swarm:{step}")
}

pub(in crate::coordination::domain) fn reservation(
    db: &Connection,
    step: &str,
) -> CoordResult<Option<Claim>> {
    let Some(row) = journal::request(db, &request_id(step)).map_err(db_err)? else {
        return Ok(None);
    };
    if row.action != RESERVE {
        return Err(conflict("步骤占用标识已被其他动作使用。"));
    }
    let claim: Claim = serde_json::from_str(&row.result_json).map_err(db_err)?;
    if row.principal_key != claim.principal
        || claim.selected.step_id != step
        || claim.submit.request_id != request_id(step)
        || row.params != fingerprint(&claim.selected)?
    {
        return Err(uncertain("步骤占用证据不一致，保留原尝试。"));
    }
    Ok(Some(claim))
}
