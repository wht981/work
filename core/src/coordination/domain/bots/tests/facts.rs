//! No catalogue, execution, or host adapter is installed by these tests.
use crate::coordination::{
    ActorContext, BotConfigDraft, ContainerFact, CoordinationFactsPort, InputRefFact, LimitFact,
    MemoryDraft, ProposalDraft, SourceAccess, StepDeliveryFact, TargetRefFact,
};
use handoff::api::coordination::User;
use handoff::api::execution::ReturnToolResult;
use std::cell::RefCell;

#[derive(Default)]
pub(super) struct Facts {
    pub hidden_config: RefCell<Option<String>>,
    pub proposal: RefCell<Option<ProposalDraft>>,
}

impl CoordinationFactsPort for Facts {
    fn verified_user(&self, id: &str) -> Option<User> {
        Some(User {
            id: id.into(),
            name: id.into(),
            revision: 1,
        })
    }
    fn bot_management_grant_valid(&self, actor: &ActorContext, _: i64) -> bool {
        actor.verified && actor.actor_kind == "user"
    }
    fn can_create_bot(&self, actor: &ActorContext) -> bool {
        actor.user_id == "owner"
    }
    fn can_manage_bot(&self, actor: &ActorContext, owner: &str) -> bool {
        actor.user_id == owner
    }
    fn can_enable_bot(&self, actor: &ActorContext, _: &str) -> bool {
        self.can_create_bot(actor)
    }
    fn can_read_scope(&self, _: &ActorContext, scope: &str) -> bool {
        scope == "scope"
    }
    fn can_write_scope(&self, actor: &ActorContext, scope: &str) -> bool {
        self.can_read_scope(actor, scope) && actor.has("write")
    }
    fn object_visible(&self, actor: &ActorContext, kind: &str, _: &str) -> bool {
        actor.user_id == "owner" && matches!(kind, "Bot" | "CoordinationProposal")
    }
    fn can_read_bot_config(&self, actor: &ActorContext, id: &str) -> bool {
        self.object_visible(actor, "Bot", id) && self.hidden_config.borrow().as_deref() != Some(id)
    }
    fn bot_config_draft(&self, name: &str) -> Option<BotConfigDraft> {
        let tools = match name {
            "review" => vec!["read".into(), "search".into()],
            "restricted" => vec!["read".into()],
            _ => return None,
        };
        Some(BotConfigDraft {
            duty: "复核".into(),
            skill_refs: vec!["skill-v1".into()],
            tools,
            harness_id: None,
            model_ref: None,
        })
    }
    fn model_in_harness(&self, harness: &str, model: &str) -> bool {
        matches!(harness, "a" | "b") && model == "common-name"
    }
    fn proposal_draft(&self, _: &str) -> Option<ProposalDraft> {
        self.proposal.borrow().clone()
    }
    fn verify_origin(&self, _: &ActorContext, kind: &str, _: &str, _: Option<&str>) -> bool {
        kind == "local"
    }
    fn limit_fact(&self, _: &str) -> Option<LimitFact> {
        Some(LimitFact {
            valid: true,
            remaining_attempts: 2,
            chain_remaining_attempts: 2,
        })
    }
    fn target_fact(&self, _: &ActorContext, _: &str) -> Option<TargetRefFact> {
        Some(TargetRefFact {
            valid: true,
            version: Some("v1".into()),
        })
    }
    fn return_scope_valid(&self, scope: &str) -> bool {
        scope == "scope"
    }
    fn bot_unhandled_tasks(&self, _: &str) -> Vec<String> {
        vec![]
    }
    fn bot_inflight_runs(&self, _: &str) -> Vec<String> {
        vec![]
    }
    fn bot_automations(&self, _: &str) -> Vec<String> {
        vec![]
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
    fn memory_draft(&self, _: &str) -> Option<MemoryDraft> {
        None
    }
    fn source_access(&self, _: &ActorContext, _: &str, _: &str) -> SourceAccess {
        panic!("unexpected memory read")
    }
    fn can_write_memory(&self, _: &ActorContext, _: &str, _: &str) -> bool {
        false
    }
    fn can_read_memory(&self, _: &ActorContext, _: &str, _: &str) -> bool {
        false
    }
    fn origin_run_id(&self, _: &str) -> Option<String> {
        None
    }
    fn evidence_readable(&self, _: &ActorContext, _: &str) -> bool {
        false
    }
    fn input_ref_version(&self, _: &ActorContext, _: &str) -> Option<InputRefFact> {
        None
    }
    fn return_scope_allows(&self, _: &str, _: &ReturnToolResult) -> bool {
        false
    }
    fn step_delivery(&self, _: &str) -> Option<StepDeliveryFact> {
        None
    }
    fn delivery_version(&self, _: &str) -> Option<String> {
        None
    }
    fn rule_authorized(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
    fn proposal_reminder_blocked(&self, _: &ActorContext, _: &str) -> Option<String> {
        None
    }
}
