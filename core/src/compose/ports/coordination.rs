mod facts;
mod memory;

use crate::compose::SessionPrincipal;
use crate::coordination::ActorContext;
use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OptionalExtension;

#[derive(Clone, Debug, Default)]
pub struct CoordHostInputs {
    pub users: Vec<handoff::api::coordination::User>,
    pub readable_scopes: std::collections::HashSet<String>,
    /// Host-trusted explicit container ids the session is authorized to manage (never coarse scope ids).
    pub manageable_containers: std::collections::HashSet<String>,
    /// Host-verified `(container_kind, container_id) -> scope_ref` ownership mapping.
    pub container_scope_bindings: std::collections::HashMap<(String, String), String>,
    pub writable_scopes: std::collections::HashSet<String>,
    pub config_drafts: std::collections::HashMap<String, crate::coordination::BotConfigDraft>,
    pub memory_drafts: std::collections::HashMap<String, crate::coordination::MemoryDraft>,
    pub proposal_drafts: std::collections::HashMap<String, crate::coordination::ProposalDraft>,
    pub trusted_origins: std::collections::HashSet<(String, String)>,
    pub return_scopes: std::collections::HashSet<String>,
    pub allowed_returns: Vec<(String, String, String, String, String, String)>,
    pub step_deliveries: std::collections::HashMap<String, crate::coordination::StepDeliveryFact>,
    pub limits: std::collections::HashMap<String, crate::coordination::LimitFact>,
    pub targets: std::collections::HashMap<String, crate::coordination::TargetRefFact>,
    pub rules: std::collections::HashSet<(String, String, String)>,
    pub automations: std::collections::HashMap<String, Vec<String>>,
    pub reminder_blocks: std::collections::HashMap<String, String>,
}

pub struct CoordFactsAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) inputs: &'a CoordHostInputs,
}

impl<'a> CoordFactsAdapter<'a> {
    pub fn for_core<P, W>(
        core: &'a crate::Core<P, W>,
        session: &'a SessionPrincipal,
        inputs: &'a CoordHostInputs,
    ) -> Self {
        Self {
            db: &core.db,
            session,
            inputs,
        }
    }
}

impl CoordFactsAdapter<'_> {
    fn actor_ok(&self, actor: &ActorContext) -> bool {
        actor.verified
            && actor.user_id == self.session.user_id
            && actor.has("read")
            && self.session.has("read")
    }

    fn has_perm(&self, actor: &ActorContext, perm: &str) -> bool {
        self.actor_ok(actor) && actor.has(perm) && self.session.has(perm)
    }

    fn participation_present_row(&self, user_id: &str, project_id: &str) -> Option<bool> {
        self.db
            .query_row(
                "SELECT present FROM coordination_participation
                 WHERE subject_kind='User' AND subject_id=?1 AND container_kind='Project' AND container_id=?2",
                params![user_id, project_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    fn can_read_scope_inner(&self, actor: &ActorContext, scope_ref: &str) -> bool {
        if !self.has_perm(actor, "read") {
            return false;
        }
        if scope_ref == self.session.scope {
            return true;
        }
        let is_project: bool = crate::ledger::table_exists(self.db, "project_projects")
            && self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM project_projects WHERE id=?1 AND removed=0)",
                    [scope_ref],
                    |r| r.get(0),
                )
                .unwrap_or(false);
        if is_project {
            // Project Participation governs
            // project scope reads; generic scope allowlists never override it.
            return self
                .participation_present_row(&actor.user_id, scope_ref)
                .unwrap_or(false);
        }
        self.inputs.readable_scopes.contains(scope_ref)
    }
}
