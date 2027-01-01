//! Only the host's grants, draft and version observations are synthetic.
use handoff::api::{coordination::User, execution::ReturnToolResult};
use records::coordination::*;

pub struct Facts {
    pub draft: Option<ProposalDraft>,
    pub chat: String,
    pub message: String,
    pub revision: i64,
    pub visible: bool,
    pub revoked: bool,
    pub trusted: bool,
}

impl CoordinationFactsPort for Facts {
    fn verified_user(&self, id: &str) -> Option<User> {
        (id == "owner").then(|| User {
            id: id.into(),
            name: id.into(),
            revision: 1,
        })
    }
    fn bot_management_grant_valid(&self, _: &ActorContext, _: i64) -> bool {
        true
    }
    fn can_create_bot(&self, _: &ActorContext) -> bool {
        true
    }
    fn bot_config_draft(&self, id: &str) -> Option<BotConfigDraft> {
        (id == "config").then(|| BotConfigDraft {
            duty: "整理任务".into(),
            skill_refs: vec![],
            tools: vec!["read".into()],
            harness_id: None,
            model_ref: None,
        })
    }
    fn can_read_scope(&self, actor: &ActorContext, id: &str) -> bool {
        id == "scope" && actor.has("read")
    }
    fn can_write_scope(&self, actor: &ActorContext, id: &str) -> bool {
        id == "scope" && actor.has("write")
    }
    fn object_visible(&self, _: &ActorContext, kind: &str, id: &str) -> bool {
        match kind {
            "CoordinationProposal" => self.visible,
            "Bot" => true,
            "Chat" => id == self.chat,
            "Message" => id == self.message,
            _ => false,
        }
    }
    fn in_scope(&self, kind: &str, id: &str, scope: &str) -> bool {
        match kind {
            "Message" => id == self.message && scope == self.chat,
            "Chat" => id == self.chat && scope == "scope",
            _ => false,
        }
    }
    fn proposal_draft(&self, id: &str) -> Option<ProposalDraft> {
        self.draft.clone().filter(|_| id == "draft-1")
    }
    fn verify_origin(&self, _: &ActorContext, kind: &str, id: &str, _: Option<&str>) -> bool {
        self.trusted && kind == "director" && id == "choice"
    }
    fn evidence_readable(&self, _: &ActorContext, id: &str) -> bool {
        id == self.message && !self.revoked
    }
    fn input_ref_version(&self, _: &ActorContext, id: &str) -> Option<InputRefFact> {
        (id == self.message).then(|| InputRefFact {
            version: self.revision.to_string(),
            readable: true,
            revoked: self.revoked,
        })
    }
    fn target_fact(&self, _: &ActorContext, id: &str) -> Option<TargetRefFact> {
        (id == "goal").then(|| TargetRefFact {
            valid: true,
            version: Some("A".into()),
        })
    }
    fn limit_fact(&self, id: &str) -> Option<LimitFact> {
        (id == "limit").then_some(LimitFact {
            valid: true,
            remaining_attempts: 1,
            chain_remaining_attempts: 1,
        })
    }
    fn return_scope_valid(&self, id: &str) -> bool {
        id == "scope"
    }
    fn can_propose_for(&self, _: &ActorContext, _: &str, _: &str) -> bool {
        false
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
    fn origin_run_id(&self, _: &str) -> Option<String> {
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
