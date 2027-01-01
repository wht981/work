use super::*;
use crate::coordination::{
    ActorContext, BotConfigDraft, ContainerFact, CoordinationFactsPort, InputRefFact, LimitFact,
    MemoryDraft, ProposalDraft, ReturnReconcileOutcome, SourceAccess, StepDeliveryFact,
    TargetRefFact,
};
use handoff::api::coordination::User;
use handoff::api::execution::{ReconcileToolReturn, ReturnToolResult, ToolReturn};
use std::collections::HashMap;

pub(super) const NOW: &str = "2026-12-25T10:00:00Z";
pub(super) const END: &str = "2026-12-25T11:00:00Z";

#[derive(Default)]
pub(super) struct Facts {
    pub hide_proposal: bool,
    pub review: bool,
    pub draft: Option<ProposalDraft>,
    pub hide_evidence: bool,
    pub revoke_input: bool,
    pub exhausted: bool,
    pub different_delivery: bool,
    pub replaced_delivery: bool,
    pub unverified_delivery: bool,
    pub revoked: bool,
    pub stale_env: bool,
    pub disabled: bool,
    pub stale_input: bool,
    pub shifted: bool,
    pub new_target: bool,
    pub wrong_scope: bool,
    pub same_session: bool,
    pub wrong_parent: bool,
    pub blocked: bool,
}

impl SwarmFacts for Facts {
    fn ready(&self, _: &ActorContext, step: &str) -> Option<Ready> {
        if self.blocked || step == "D" {
            return None;
        }
        Some(Ready {
            selected: if self.shifted {
                shifted(step)
            } else {
                selection(step)
            },
            parallelism: 2,
            origin: Some(Origin {
                run_id: if self.wrong_parent { "other" } else { "parent" }.into(),
                revision: 4,
                call_id: Some(format!("call-{step}")),
            }),
            candidates: (if step == "C" {
                ["three", "one", "two"]
            } else {
                ["one", "two", "three"]
            })
            .into_iter()
            .map(|id| Worker {
                bot_id: id.into(),
                scope_id: format!("scope-{id}-{step}"),
                scope_revision: 3,
                config_version: if self.disabled { 2 } else { 1 },
                capability_revision: 7,
                session_id: if self.same_session {
                    "original".into()
                } else {
                    format!("session-{id}-{step}")
                },
            })
            .collect(),
        })
    }

    fn authority(
        &self,
        _: &ActorContext,
        item: &Selection,
        worker: &Worker,
    ) -> Option<(ExecutionScope, ExecutionGrant)> {
        let id = if self.wrong_scope {
            "unrelated".into()
        } else {
            format!("scope-{}-{}", worker.bot_id, item.step_id)
        };
        Some((
            ExecutionScope {
                id: id.clone(),
                revision: 3,
                actor_id: "user".into(),
                account_id: "acct-local".into(),
                profile_id: "prof-local".into(),
                target_id: "report".into(),
                target_version: "v2".into(),
                limits_ref: "budget".into(),
                capability_revision: if self.stale_env { 6 } else { 7 },
                expires_at: END.into(),
                origin_id: "local".into(),
                action: "review".into(),
                content_ref: "input@v2".into(),
                route_ref: worker.session_id.clone(),
            },
            ExecutionGrant {
                id: format!("grant-{id}"),
                scope_id: id,
                scope_revision: 3,
                authority_id: "user".into(),
                permission: "execute".into(),
                revision: 1,
                expires_at: END.into(),
                revoked: self.revoked,
                spent_by: None,
            },
        ))
    }
}

pub(super) fn shifted(step: &str) -> Selection {
    Selection {
        input_versions: vec![("input".into(), "v3".into())],
        ..selection(step)
    }
}

pub(super) fn selection(step: &str) -> Selection {
    Selection {
        confirmation_id: "confirm".into(),
        proposal_id: "proposal".into(),
        proposal_revision: 2,
        step_id: step.into(),
        task_id: "task".into(),
        graph_revision: 9,
        target_version: "v2".into(),
        input_versions: vec![("input".into(), "v2".into())],
    }
}

// Only the facts used by this path are available to the fixture.
impl CoordinationFactsPort for Facts {
    fn bot_management_grant_valid(&self, actor: &ActorContext, _: i64) -> bool {
        actor.verified && actor.actor_kind == "user" && actor.user_id == "user"
    }

    fn verified_user(&self, id: &str) -> Option<User> {
        (id == "user").then(|| User {
            id: id.into(),
            name: "Test".into(),
            revision: 1,
        })
    }
    fn can_read_scope(&self, _: &ActorContext, s: &str) -> bool {
        s == "scope"
    }
    fn can_write_scope(&self, _: &ActorContext, s: &str) -> bool {
        s == "scope"
    }
    fn object_visible(&self, _: &ActorContext, kind: &str, _: &str) -> bool {
        !(self.hide_proposal && kind == "CoordinationProposal")
    }
    fn verify_origin(&self, _: &ActorContext, kind: &str, id: &str, _: Option<&str>) -> bool {
        (kind == "tool" && id == "origin")
            || (self.review && kind == "director" && id == "selection-7")
    }
    fn origin_run_id(&self, id: &str) -> Option<String> {
        (id == "origin").then(|| "parent".into())
    }
    fn target_fact(&self, _: &ActorContext, _: &str) -> Option<TargetRefFact> {
        Some(TargetRefFact {
            valid: true,
            version: Some(if self.new_target { "v3" } else { "v2" }.into()),
        })
    }
    fn input_ref_version(&self, _: &ActorContext, _: &str) -> Option<InputRefFact> {
        Some(InputRefFact {
            readable: true,
            revoked: self.revoke_input,
            version: if self.stale_input || self.shifted {
                "v3"
            } else {
                "v2"
            }
            .into(),
        })
    }
    fn limit_fact(&self, _: &str) -> Option<LimitFact> {
        Some(LimitFact {
            valid: true,
            remaining_attempts: 1,
            chain_remaining_attempts: i64::from(!self.exhausted),
        })
    }
    fn return_scope_valid(&self, s: &str) -> bool {
        s == "return"
    }
    fn return_scope_allows(&self, s: &str, _: &ReturnToolResult) -> bool {
        s == "return"
    }
    fn delivery_version(&self, _: &str) -> Option<String> {
        Some("v2".into())
    }
    fn step_delivery(&self, id: &str) -> Option<StepDeliveryFact> {
        assert!(matches!(id, "A" | "B"));
        Some(StepDeliveryFact {
            delivery_id: if self.replaced_delivery {
                "other"
            } else {
                "result"
            }
            .into(),
            version: if self.different_delivery { "v3" } else { "v2" }.into(),
            verified: !self.unverified_delivery,
        })
    }
    fn can_create_bot(&self, _: &ActorContext) -> bool {
        self.review
    }
    fn can_manage_bot(&self, _: &ActorContext, _: &str) -> bool {
        false
    }
    fn can_enable_bot(&self, _: &ActorContext, _: &str) -> bool {
        false
    }
    fn can_manage_team(&self, _: &ActorContext, _: &str) -> bool {
        false
    }
    fn can_manage_participation(
        &self,
        _: &ActorContext,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
    ) -> bool {
        false
    }
    fn can_propose_for(&self, _: &ActorContext, _: &str, _: &str) -> bool {
        false
    }
    fn in_scope(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
    fn container_fact(&self, _: &str, _: &str) -> Option<ContainerFact> {
        None
    }
    fn scope_contains(&self, _: &str, _: &str) -> bool {
        false
    }
    fn bot_config_draft(&self, id: &str) -> Option<BotConfigDraft> {
        (self.review && id == "config").then(|| BotConfigDraft {
            duty: "review".into(),
            skill_refs: vec![],
            tools: vec!["read".into(), "review".into()],
            harness_id: None,
            model_ref: None,
        })
    }
    fn model_in_harness(&self, _: &str, _: &str) -> bool {
        false
    }
    fn memory_draft(&self, _: &str) -> Option<MemoryDraft> {
        None
    }
    fn source_access(&self, _: &ActorContext, _: &str, _: &str) -> SourceAccess {
        unreachable!()
    }
    fn can_write_memory(&self, _: &ActorContext, _: &str, _: &str) -> bool {
        false
    }
    fn can_read_memory(&self, _: &ActorContext, _: &str, _: &str) -> bool {
        false
    }
    fn proposal_draft(&self, id: &str) -> Option<ProposalDraft> {
        self.draft.clone().filter(|_| id == "review-1")
    }
    fn evidence_readable(&self, _: &ActorContext, id: &str) -> bool {
        self.review && id == "a" && !self.hide_evidence
    }
    fn rule_authorized(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
    fn bot_inflight_runs(&self, _: &str) -> Vec<String> {
        vec![]
    }
    fn bot_unhandled_tasks(&self, _: &str) -> Vec<String> {
        vec![]
    }
    fn bot_automations(&self, _: &str) -> Vec<String> {
        vec![]
    }
    fn proposal_reminder_blocked(&self, _: &ActorContext, _: &str) -> Option<String> {
        None
    }
}

#[derive(Default)]
pub(super) struct Sim {
    pub runs: HashMap<String, Run>,
    pub reads: std::cell::Cell<usize>,
    pub links: usize,
    pub sends: usize,
}

impl Sim {
    pub fn start(&mut self, claim: &Claim) {
        let mut child = self.runs["parent"].clone();
        child.id = format!("run-{}", claim.selected.step_id);
        child.request_id.clone_from(&claim.submit.request_id);
        child.scope_id.clone_from(&claim.submit.scope_id);
        child.grant_id.clone_from(&claim.grant_id);
        child.session_id = Some(claim.session_id.clone());
        child.bot_id = Some(claim.bot_id.clone());
        child
            .target_version
            .clone_from(&claim.selected.target_version);
        assert!(self.runs.insert(child.id.clone(), child).is_none());
    }
}

impl ExecutionCoordinationPort for Sim {
    fn run(&self, id: &str) -> Option<Run> {
        self.reads.set(self.reads.get() + 1);
        self.runs.get(id).cloned()
    }
    fn link_run_origin(&mut self, child: &str, parent: &str) -> CoordResult<()> {
        self.links += 1;
        self.runs.get_mut(child).unwrap().parent_run_id = Some(parent.into());
        Ok(())
    }
    fn return_tool_result(
        &mut self,
        _: &ActorContext,
        _: &str,
        r: &ReturnToolResult,
    ) -> CoordResult<ToolReturn> {
        self.sends += 1;
        Ok(ToolReturn {
            id: "receipt".into(),
            revision: 1,
            state: "unknown".into(),
            route_id: "route".into(),
            run_id: r.run_id.clone(),
            review_run_id: r.review_run_id.clone(),
            call_id: r.call_id.clone(),
            version: r.version.clone(),
            delivery_id: r.delivery_id.clone(),
        })
    }
    fn reconcile_tool_return(
        &mut self,
        _: &ActorContext,
        _: &str,
        _: &ReconcileToolReturn,
    ) -> CoordResult<ReturnReconcileOutcome> {
        unreachable!()
    }
}
