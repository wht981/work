use crate::coordination::{
    ActorContext, BotConfigDraft, ContainerFact, CoordinationFactsPort, InputRefFact, LimitFact,
    MemoryDraft, ProposalDraft, SourceAccess, StepDeliveryFact, TargetRefFact,
};
use handoff::api::coordination::User;
use handoff::api::execution::ReturnToolResult;
use std::collections::HashMap;

/// No execution port. Only the explicitly listed facts are present.
pub(super) struct Facts {
    pub(super) draft_ref: &'static str,
    pub(super) draft: Option<ProposalDraft>,
    pub(super) trusted: bool,
    pub(super) inputs: HashMap<String, InputRefFact>,
    pub(super) target: TargetRefFact,
    pub(super) visible: bool,
    pub(super) proposal_visible: bool,
    pub(super) message_visible: bool,
    pub(super) message_in_chat: bool,
}

impl Facts {
    pub(super) fn new() -> Self {
        Self {
            draft_ref: super::DRAFT,
            draft: None,
            trusted: true,
            visible: true,
            proposal_visible: true,
            message_visible: true,
            message_in_chat: true,
            inputs: [("a", "A"), ("b", "B")]
                .into_iter()
                .map(|(id, v)| {
                    (
                        id.into(),
                        InputRefFact {
                            version: v.into(),
                            readable: true,
                            revoked: false,
                        },
                    )
                })
                .collect(),
            target: TargetRefFact {
                valid: true,
                version: Some("C".into()),
            },
        }
    }
}

impl CoordinationFactsPort for Facts {
    fn verified_user(&self, id: &str) -> Option<User> {
        matches!(id, "owner" | "peer").then(|| User {
            id: id.into(),
            name: id.into(),
            revision: 1,
        })
    }
    fn bot_management_grant_valid(&self, actor: &ActorContext, _: i64) -> bool {
        actor.verified && actor.actor_kind == "user"
    }
    fn can_create_bot(&self, _: &ActorContext) -> bool {
        true
    }
    fn can_manage_bot(&self, actor: &ActorContext, owner: &str) -> bool {
        actor.user_id == owner
    }
    fn can_enable_bot(&self, _: &ActorContext, _: &str) -> bool {
        false
    }
    fn bot_config_draft(&self, id: &str) -> Option<BotConfigDraft> {
        matches!(id, "config" | "read-only").then(|| BotConfigDraft {
            duty: "核对依据".into(),
            skill_refs: vec![],
            tools: if id == "read-only" {
                vec!["read".into()]
            } else {
                vec!["read".into(), "review".into()]
            },
            harness_id: None,
            model_ref: None,
        })
    }
    fn can_read_scope(&self, actor: &ActorContext, scope: &str) -> bool {
        scope == "project" && actor.has("read")
    }
    fn can_write_scope(&self, actor: &ActorContext, scope: &str) -> bool {
        scope == "project" && actor.has("write")
    }
    fn can_propose_for(&self, _: &ActorContext, _: &str, _: &str) -> bool {
        false
    }
    fn object_visible(&self, _: &ActorContext, kind: &str, id: &str) -> bool {
        self.visible
            && match (kind, id) {
                ("Bot", _) | ("Chat", "chat") => true,
                ("Message", "a") => self.message_visible,
                ("CoordinationProposal", _) => self.proposal_visible,
                _ => false,
            }
    }
    fn proposal_draft(&self, id: &str) -> Option<ProposalDraft> {
        if id == self.draft_ref {
            self.draft.clone()
        } else {
            None
        }
    }
    fn verify_origin(
        &self,
        actor: &ActorContext,
        kind: &str,
        origin: &str,
        bot: Option<&str>,
    ) -> bool {
        self.trusted
            && matches!(actor.user_id.as_str(), "owner" | "peer")
            && matches!(kind, "director" | "local")
            && origin == "selection-7"
            && (kind == "local" || bot.is_some())
    }
    fn evidence_readable(&self, _: &ActorContext, id: &str) -> bool {
        self.inputs.get(id).is_some_and(|f| f.readable)
    }
    fn input_ref_version(&self, _: &ActorContext, id: &str) -> Option<InputRefFact> {
        self.inputs.get(id).cloned()
    }
    fn limit_fact(&self, id: &str) -> Option<LimitFact> {
        (id == "one").then_some(LimitFact {
            valid: true,
            remaining_attempts: 1,
            chain_remaining_attempts: 1,
        })
    }
    fn target_fact(&self, _: &ActorContext, id: &str) -> Option<TargetRefFact> {
        matches!(id, "review" | "other").then(|| self.target.clone())
    }
    fn return_scope_valid(&self, id: &str) -> bool {
        id == "project"
    }
    fn origin_run_id(&self, _: &str) -> Option<String> {
        None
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
    fn in_scope(&self, kind: &str, id: &str, scope: &str) -> bool {
        match (kind, id, scope) {
            ("Chat", "chat", "project") => true,
            ("Message", "a", "chat") => self.message_in_chat,
            _ => false,
        }
    }
    fn container_fact(&self, _: &str, _: &str) -> Option<ContainerFact> {
        None
    }
    fn scope_contains(&self, _: &str, _: &str) -> bool {
        false
    }
    fn model_in_harness(&self, _: &str, _: &str) -> bool {
        false
    }
    fn memory_draft(&self, _: &str) -> Option<MemoryDraft> {
        None
    }
    fn source_access(&self, _: &ActorContext, _: &str, _: &str) -> SourceAccess {
        SourceAccess {
            readable: false,
            versioned: false,
            revoked: true,
        }
    }
    fn can_write_memory(&self, _: &ActorContext, _: &str, _: &str) -> bool {
        false
    }
    fn can_read_memory(&self, _: &ActorContext, _: &str, _: &str) -> bool {
        false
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
