//! Integration adapters and trusted session-bound entry points for #74.
//!
//! All eight public API modules are registered in `lib.rs` and share one Core
//! SQLite connection and the v4 schema (`core/migrations/004.sql`). External
//! callers never receive or pass a raw `Connection`: they pass a trusted
//! [`SessionPrincipal`] built by the host from a verified session (never
//! deserialized from client IPC) plus explicit narrow ports. Per-domain
//! rollback simply swaps an adapter or stops calling one domain facade without
//! affecting the other domains or desktop IPC v1.

mod ports;

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::BTreeSet;

use handoff::api::coordination::{Participation, SetParticipation};
use handoff::api::execution::ReturnToolResult;
use handoff::api::project::{
    ChangeProject, ChangeTask, ConfirmRemoval, CreateProject, CreateTask, PreviewRemoval,
    ReadProject, ReadTask, ReadTaskLinks, SetProjectLink, SetTaskLink, TransferTaskLink,
};
use handoff::api::{code, ApiError};
use rusqlite::{params, OptionalExtension};

use crate::chat::ChatAuth;
use crate::coordination::{
    self, CoordinationDomain, ReconcileReturnView, StepReturnView, StepRunLinkView,
};
use crate::delivery::{Access, DeliveryApi, Grant};
use crate::dispatch::{DispatchCaller, ExecutionPort, ReconcilePort};
use crate::events::{
    EventsDomain, Failure as EventsFailure, IncomingEvent, IngestOutcome, ViewPageResult,
};
use handoff::api::events::{
    QueryView, ReadViewChanges, RebuildView, SubscribeView, ViewQuery, ViewSubscription,
};

pub use ports::{
    ChatExecAdapter, ChatHarnessAdapter, CoordFactsAdapter, CoordHostInputs, CoreExecutionBridge,
    DeliveryEvidenceAdapter, EventsAccessAdapter, EventsSnapshotsAdapter, MaterialsAccessAdapter,
    MaterialsScopeAdapter, ProjectAccessAdapter, ProjectFactAdapter, ScopeGrantFact,
    TargetCatalogAdapter,
};

/// Convert a stored project event to an `IncomingEvent` with verified domain
/// source `"project"` and top-level event name (`kind`), never `payload.kind`.
pub fn project_event_to_incoming(
    event: &crate::project::StoredEvent,
    archive: &str,
    account: &str,
) -> IncomingEvent {
    IncomingEvent::new(
        archive,
        "project",
        account,
        event.kind.clone(),
        event.payload.clone(),
    )
}

/// Convert a stored chat event row to its exact contract payload and domain source `"chat"`.
pub fn chat_event_to_incoming(
    row: &crate::chat::ChatEventRow,
    archive: &str,
    account: &str,
) -> IncomingEvent {
    let payload = match row.kind.as_str() {
        "CheckpointSaved" => serde_json::json!({
            "eventId": row.event_id,
            "chatId": row.chat_id,
            "checkpointId": row.checkpoint_id,
            "draftId": row.draft_id,
            "draftRevision": row.draft_revision,
        }),
        "MessageSaved" => serde_json::json!({
            "eventId": row.event_id,
            "chatId": row.chat_id,
            "messageId": row.message_id,
            "revision": row.revision,
        }),
        _ => serde_json::json!({
            "eventId": row.event_id,
            "chatId": row.chat_id,
            "revision": row.revision,
            "change": row.detail,
        }),
    };
    IncomingEvent::new(archive, "chat", account, row.kind.clone(), payload)
}

/// Convert a dispatch `ExecutionEvent` to `IncomingEvent` (`source = "execution"`).
pub fn execution_event_to_incoming(
    event: &crate::dispatch::ExecutionEvent,
    archive: &str,
    account: &str,
) -> IncomingEvent {
    let (kind, value) = match event {
        crate::dispatch::ExecutionEvent::RunChanged(e) => {
            ("RunChanged", serde_json::to_value(e).unwrap_or_default())
        }
        crate::dispatch::ExecutionEvent::ReceiptRecorded(e) => (
            "ReceiptRecorded",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::dispatch::ExecutionEvent::ExecutionGrantChanged(e) => (
            "ExecutionGrantChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::dispatch::ExecutionEvent::RunApprovalChanged(e) => (
            "RunApprovalChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::dispatch::ExecutionEvent::RunStopChanged(e) => (
            "RunStopChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::dispatch::ExecutionEvent::ToolReturnChanged(e) => (
            "ToolReturnChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
    };
    IncomingEvent::new(archive, "execution", account, kind, value)
}

/// Convert a coordination domain event enum to `IncomingEvent` (`source = "coordination"`,
/// `kind` = contract event name, not `ParticipantChanged.payload.kind`).
pub fn coordination_event_to_incoming(
    event: &crate::coordination::CoordinationEvent,
    archive: &str,
    account: &str,
) -> IncomingEvent {
    let (kind, value) = match event {
        crate::coordination::CoordinationEvent::ParticipantChanged(e) => (
            "ParticipantChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::coordination::CoordinationEvent::DirectorChanged(e) => (
            "DirectorChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::coordination::CoordinationEvent::CoordinationChanged(e) => (
            "CoordinationChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::coordination::CoordinationEvent::InvitationChanged(e) => (
            "InvitationChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
    };
    IncomingEvent::new(archive, "coordination", account, kind, value)
}

pub use handoff::api::coordination::User;

/// Trusted host-verified session identity and current effective permissions.
/// Not serializable: pages/IPC payloads cannot construct it directly.
#[derive(Clone, Debug)]
pub struct SessionPrincipal {
    actor_id: String,
    user_id: String,
    actor_kind: String,
    source_id: String,
    account_id: String,
    profile_id: String,
    permissions: BTreeSet<String>,
    manager: bool,
    archive: String,
    scope: String,
    purpose: String,
    grant_revision: i64,
    grant_expires_at: i64,
    online: bool,
}

impl SessionPrincipal {
    pub fn for_user(
        user_id: &str,
        source_id: &str,
        account_id: &str,
        profile_id: &str,
        archive: &str,
        scope: &str,
        permissions: &[&str],
    ) -> Self {
        Self {
            actor_id: user_id.to_string(),
            user_id: user_id.to_string(),
            actor_kind: "user".to_string(),
            source_id: source_id.to_string(),
            account_id: account_id.to_string(),
            profile_id: profile_id.to_string(),
            permissions: permissions.iter().map(|s| s.to_string()).collect(),
            manager: false,
            archive: archive.to_string(),
            scope: scope.to_string(),
            purpose: "work".to_string(),
            grant_revision: 1,
            grant_expires_at: 4_000_000_000,
            online: true,
        }
    }

    pub fn as_bot_actor(mut self, bot_actor_id: &str) -> Self {
        self.actor_id = bot_actor_id.to_string();
        self.actor_kind = "bot".to_string();
        self
    }

    pub fn with_manager(mut self, manager: bool) -> Self {
        self.manager = manager;
        self
    }

    pub fn with_purpose(mut self, purpose: &str) -> Self {
        self.purpose = purpose.to_string();
        self
    }

    pub fn with_grant_expiry(mut self, revision: i64, expires_at_secs: i64) -> Self {
        self.grant_revision = revision;
        self.grant_expires_at = expires_at_secs;
        self
    }

    pub fn offline(mut self) -> Self {
        self.online = false;
        self
    }

    pub fn without_permission(mut self, permission: &str) -> Self {
        self.permissions.remove(permission);
        self
    }

    pub fn with_permission(mut self, permission: &str) -> Self {
        self.permissions.insert(permission.to_string());
        self
    }

    pub fn has(&self, permission: &str) -> bool {
        self.permissions.contains(permission)
    }

    pub fn require(&self, permission: &str) -> Result<(), ApiError> {
        if self.has(permission) {
            Ok(())
        } else {
            Err(ApiError::new(
                code::NOT_PERMITTED,
                format!("会话缺少有效权限 {permission}。"),
                None,
                &["重新授权", "仅保留可核实读取"],
            ))
        }
    }

    pub fn actor_id(&self) -> &str {
        &self.actor_id
    }

    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub fn profile_id(&self) -> &str {
        &self.profile_id
    }

    pub fn source_id(&self) -> &str {
        &self.source_id
    }

    pub fn scope(&self) -> &str {
        &self.scope
    }

    pub fn chat_auth(&self) -> ChatAuth {
        ChatAuth {
            actor: self.actor_id.clone(),
            account_id: self.account_id.clone(),
            profile_id: self.profile_id.clone(),
            read: self.has("read"),
            write: self.has("write"),
            execute: self.has("execute"),
            dispose: self.has("dispose"),
            external_read: self.has("external_read"),
        }
    }

    pub fn dispatch_caller(&self, source_id: &str) -> DispatchCaller {
        DispatchCaller {
            source_id: source_id.to_string(),
            actor_id: self.actor_id.clone(),
            account_id: self.account_id.clone(),
            profile_id: self.profile_id.clone(),
            permissions: self.permissions.iter().cloned().collect(),
            manager: self.manager,
        }
    }

    pub fn actor_context(&self) -> coordination::ActorContext {
        coordination::ActorContext {
            user_id: self.user_id.clone(),
            source_id: self.source_id.clone(),
            account_id: self.account_id.clone(),
            profile_id: self.profile_id.clone(),
            actor_kind: self.actor_kind.clone(),
            permissions: self.permissions.iter().cloned().collect(),
            verified: true,
        }
    }

    pub fn reader(&self) -> crate::events::Reader {
        crate::events::Reader::new(
            &self.archive,
            &self.actor_id,
            &self.account_id,
            &self.scope,
            &self.purpose,
        )
    }

    pub fn delivery_access(&self) -> Access {
        Access {
            read: if self.has("read") {
                Grant::Live
            } else {
                Grant::Revoked
            },
            write: if self.has("write") {
                Grant::Live
            } else {
                Grant::Revoked
            },
            external_read: if self.has("external_read") {
                Grant::Live
            } else {
                Grant::Revoked
            },
            actor_id: self.actor_id.clone(),
        }
    }
}

/// Concrete chat service type with composed adapters. Owned by value inside a
/// short scope, so it never overlaps subsequent `Core` method calls.
pub type ComposedChat<'a, P, W> =
    crate::chat::Chat<'a, ChatHarnessAdapter<'a>, ChatExecAdapter<'a, P, W>>;

fn d_err(reason: impl Into<String>) -> EventsFailure {
    EventsFailure::Unavailable(reason.into())
}

fn err_invalid(reason: &str) -> ApiError {
    ApiError::new(code::INVALID, reason, None, &["修正参数"])
}

impl<P, W> crate::Core<P, W> {
    fn rfc3339_secs(&self, now: &str) -> i64 {
        self.db
            .query_row("SELECT CAST(strftime('%s', ?1) AS INTEGER)", [now], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .ok()
            .flatten()
            .unwrap_or(0)
    }

    // ---- Chat ------------------------------------------------------------

    /// Short-lived `Chat` scope on the shared Core connection. The returned
    /// closure runs while `chat` borrows shared `&Connection` and `&Core`; once
    /// `f` returns, all borrows are released and `Core` can be used again.
    pub fn with_chat<'c, T>(
        &'c self,
        session: &'c SessionPrincipal,
        now: i64,
        exec_port: Option<&'c mut dyn ExecutionPort>,
        reconcile_port: Option<&'c mut dyn ReconcilePort>,
        f: impl FnOnce(&mut ComposedChat<'c, P, W>) -> T,
    ) -> T {
        let harness = ChatHarnessAdapter {
            db: &self.db,
            session,
            now,
        };
        let exec = ChatExecAdapter {
            core: self,
            session,
            now,
            exec_port: RefCell::new(exec_port),
            reconcile_port: RefCell::new(reconcile_port),
        };
        let mut chat = ComposedChat {
            db: &self.db,
            harness,
            exec,
        };
        f(&mut chat)
    }

    /// Bind an already-approved `dispatch_grant` (from explicit `decide_grant`)
    /// to chat's `(harness_id, model_id, generation)` key, persisted on disk.
    /// Never approves a grant on its own.
    pub fn compose_bind_chat_grant(
        &self,
        session: &SessionPrincipal,
        grant_id: &str,
        harness_id: &str,
        model_id: Option<&str>,
        generation: i64,
    ) -> Result<(), ApiError> {
        session.require("read")?;
        let row: Option<(String, i64, bool)> = self
            .db
            .query_row(
                "SELECT s.id, s.generation, g.revoked
                 FROM dispatch_grant g JOIN dispatch_scope s ON s.id=g.scope_id
                 WHERE g.id=?1 AND g.permission='execute' AND s.account_id=?2 AND s.profile_id=?3
                   AND s.actor_id=?4",
                params![
                    grant_id,
                    session.account_id,
                    session.profile_id,
                    session.actor_id
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| ApiError::new(code::TEMPORARILY_UNAVAILABLE, e.to_string(), None, &[]))?;
        let Some((scope_id, scope_gen, revoked)) = row else {
            return Err(err_invalid("待绑定许可不是该主体已登记的 execute 许可。"));
        };
        if revoked || scope_gen != generation {
            return Err(err_invalid("许可已撤回或代次不匹配，不能绑定到当前代次。"));
        }
        self.db
            .execute(
                "INSERT INTO compose_grant_binding(grant_id, scope_id, harness_id, model_id, generation, source_id, account_id, profile_id)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(grant_id) DO UPDATE SET
                    scope_id=excluded.scope_id, harness_id=excluded.harness_id, model_id=excluded.model_id,
                    generation=excluded.generation",
                params![
                    grant_id,
                    scope_id,
                    harness_id,
                    model_id.unwrap_or(""),
                    generation,
                    session.source_id,
                    session.account_id,
                    session.profile_id
                ],
            )
            .map_err(|e| ApiError::new(code::TEMPORARILY_UNAVAILABLE, e.to_string(), None, &[]))?;
        Ok(())
    }

    // ---- Project (trusted actor bound from session) -----------------------

    fn project_actor(
        &self,
        session: &SessionPrincipal,
        perm: &str,
    ) -> Result<String, crate::project::Failure> {
        if session.has(perm) {
            Ok(session.actor_id.clone())
        } else {
            Err(crate::project::Failure::Denied)
        }
    }

    pub fn compose_read_project(
        &self,
        session: &SessionPrincipal,
        req: &ReadProject,
    ) -> Result<Vec<crate::project::ProjectView>, crate::project::Failure> {
        self.project_actor(session, "read")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.read_project(req)
    }

    pub fn compose_create_project(
        &self,
        session: &SessionPrincipal,
        req: &CreateProject,
    ) -> Result<handoff::api::project::Project, crate::project::Failure> {
        let actor = self.project_actor(session, "write")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.create_project(&actor, req)
    }

    pub fn compose_change_project(
        &self,
        session: &SessionPrincipal,
        req: &ChangeProject,
    ) -> Result<handoff::api::project::Project, crate::project::Failure> {
        let actor = self.project_actor(session, "write")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.change_project(&actor, req)
    }

    pub fn compose_set_project_link(
        &self,
        session: &SessionPrincipal,
        req: &SetProjectLink,
    ) -> Result<crate::project::LinkWrite, crate::project::Failure> {
        let actor = self.project_actor(session, "write")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.set_project_link(&actor, req)
    }

    pub fn compose_read_task(
        &self,
        session: &SessionPrincipal,
        req: &ReadTask,
    ) -> Result<Vec<crate::project::TaskView>, crate::project::Failure> {
        self.project_actor(session, "read")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.read_task(req)
    }

    pub fn compose_create_task(
        &self,
        session: &SessionPrincipal,
        req: &CreateTask,
    ) -> Result<handoff::api::project::Task, crate::project::Failure> {
        let actor = self.project_actor(session, "write")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.create_task(&actor, req)
    }

    pub fn compose_change_task(
        &self,
        session: &SessionPrincipal,
        req: &ChangeTask,
    ) -> Result<handoff::api::project::Task, crate::project::Failure> {
        let actor = self.project_actor(session, "write")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.change_task(&actor, req)
    }

    pub fn compose_read_task_links(
        &self,
        session: &SessionPrincipal,
        req: &ReadTaskLinks,
    ) -> Result<crate::project::TaskLinksResult, crate::project::Failure> {
        self.project_actor(session, "read")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.read_task_links(req)
    }

    pub fn compose_set_task_link(
        &self,
        session: &SessionPrincipal,
        req: &SetTaskLink,
    ) -> Result<i64, crate::project::Failure> {
        let actor = self.project_actor(session, "write")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.set_task_link(&actor, req)
    }

    pub fn compose_transfer_task_link(
        &self,
        session: &SessionPrincipal,
        req: &TransferTaskLink,
    ) -> Result<(i64, i64), crate::project::Failure> {
        let actor = self.project_actor(session, "write")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.transfer_task_link(&actor, req)
    }

    pub fn compose_preview_removal(
        &self,
        session: &SessionPrincipal,
        req: &PreviewRemoval,
    ) -> Result<crate::project::Preview, crate::project::Failure> {
        self.project_actor(session, "read")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.preview_removal(req)
    }

    pub fn compose_confirm_removal(
        &self,
        session: &SessionPrincipal,
        req: &ConfirmRemoval,
    ) -> Result<crate::project::RemovalResult, crate::project::Failure> {
        let actor = self.project_actor(session, "write")?;
        let access = ProjectAccessAdapter {
            db: &self.db,
            session,
        };
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        d.confirm_removal(&actor, req)
    }

    /// Project membership is projected read-only from coordination's
    /// Participation ledger (never a second member table in project).
    pub fn compose_project_members(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        project_id: &str,
    ) -> coordination::CoordResult<Vec<Participation>> {
        session.require("read")?;
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        d.project_participation_projection(&self.db, &session.actor_context(), project_id)
    }

    // ---- Coordination ----------------------------------------------------

    pub fn compose_set_participation(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        req: &SetParticipation,
    ) -> coordination::CoordResult<coordination::SetParticipationResult> {
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        d.set_participation(&self.db, &session.actor_context(), now, req)
    }

    pub fn compose_read_coordination(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        req: &handoff::api::coordination::ReadCoordination,
    ) -> coordination::CoordResult<coordination::ReadCoordinationResult> {
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        d.read_coordination(&self.db, &session.actor_context(), now, req)
    }

    pub fn compose_coord_link_step_run<'a>(
        &'a self,
        session: &'a SessionPrincipal,
        inputs: &'a CoordHostInputs,
        now: &str,
        proposal_id: &str,
        step_id: &str,
        child_run_id: &str,
        exec_port: Option<&'a mut dyn ExecutionPort>,
    ) -> coordination::CoordResult<StepRunLinkView> {
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        let actor = session.actor_context();
        let bridge = CoreExecutionBridge {
            core: self,
            session,
            now: self.rfc3339_secs(now),
            exec_port: RefCell::new(exec_port),
            reconcile_port: RefCell::new(None),
        };
        let plan = d.link_step_run_precheck(
            &self.db,
            &actor,
            now,
            proposal_id,
            step_id,
            child_run_id,
            &bridge,
        )?;
        let mut bridge = bridge;
        plan.apply_bridge(&mut bridge)?;
        d.link_step_run_commit(&self.db, &actor, now, &plan)
    }

    pub fn compose_coord_return_to_origin<'a>(
        &'a self,
        session: &'a SessionPrincipal,
        inputs: &'a CoordHostInputs,
        now: &str,
        step_id: &str,
        req: &ReturnToolResult,
        exec_port: &'a mut dyn ExecutionPort,
    ) -> coordination::CoordResult<StepReturnView> {
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        let actor = session.actor_context();
        let mut bridge = CoreExecutionBridge {
            core: self,
            session,
            now: self.rfc3339_secs(now),
            exec_port: RefCell::new(Some(exec_port)),
            reconcile_port: RefCell::new(None),
        };
        match d.return_to_origin_precheck(&self.db, &actor, now, step_id, req)? {
            coordination::ReturnOriginPlan::Replay(mut view) => {
                view.replayed = true;
                Ok(view)
            }
            coordination::ReturnOriginPlan::Ready(ready) => {
                let tr = ready.run_bridge(&actor, now, &mut bridge)?;
                d.return_to_origin_commit(&self.db, &actor, now, &ready, &tr)
            }
        }
    }

    pub fn compose_coord_reconcile_tool_return<'a>(
        &'a self,
        session: &'a SessionPrincipal,
        inputs: &'a CoordHostInputs,
        now: &str,
        req: &handoff::api::execution::ReconcileToolReturn,
        reconcile_port: &'a mut dyn ReconcilePort,
    ) -> coordination::CoordResult<ReconcileReturnView> {
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        let actor = session.actor_context();
        let mut bridge = CoreExecutionBridge {
            core: self,
            session,
            now: self.rfc3339_secs(now),
            exec_port: RefCell::new(None),
            reconcile_port: RefCell::new(Some(reconcile_port)),
        };
        match d.reconcile_tool_return_precheck(&self.db, &actor, now, req)? {
            coordination::ReconcileReturnPlan::Replay(mut view) => {
                view.replayed = true;
                Ok(view)
            }
            coordination::ReconcileReturnPlan::Query(qplan) => {
                let outcome = qplan.run_bridge(&actor, now, &mut bridge)?;
                d.reconcile_tool_return_commit(&self.db, &actor, now, &qplan, &outcome)
            }
        }
    }

    // ---- Events ----------------------------------------------------------

    fn with_events<T>(
        &self,
        session: &SessionPrincipal,
        now: i64,
        f: impl FnOnce(&mut EventsDomain<'_>) -> Result<T, EventsFailure>,
    ) -> Result<T, EventsFailure> {
        crate::events::init(&self.db).map_err(|e| d_err(e.to_string()))?;
        let access = EventsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let snapshots = EventsSnapshotsAdapter {
            db: &self.db,
            session,
        };
        let mut d = EventsDomain::new(&self.db, &access, &snapshots);
        d.set_now(now);
        d.set_local_archive(Some(session.archive.clone()));
        f(&mut d)
    }

    pub fn compose_ingest_events(
        &self,
        session: &SessionPrincipal,
        now: i64,
        events: Vec<IncomingEvent>,
    ) -> Result<Vec<IngestOutcome>, EventsFailure> {
        self.with_events(session, now, |d| d.ingest_events(events))
    }

    pub fn compose_query_view(
        &self,
        session: &SessionPrincipal,
        now: i64,
        action: &QueryView,
        query: &ViewQuery,
    ) -> Result<ViewPageResult, EventsFailure> {
        self.with_events(session, now, |d| {
            d.query_view(&session.reader(), action, query)
        })
    }

    pub fn compose_subscribe_view(
        &self,
        session: &SessionPrincipal,
        now: i64,
        action: &SubscribeView,
        query: &ViewQuery,
    ) -> Result<ViewSubscription, EventsFailure> {
        if query.id != action.query_id {
            return Err(EventsFailure::Invalid(
                "SubscribeView.queryId 与传入 ViewQuery.id 不一致".to_string(),
            ));
        }
        // Validate caller's query matches the registered query spec before subscribing.
        let stored: Option<String> = self
            .db
            .query_row(
                "SELECT spec FROM events_queries WHERE archive=?1 AND query_id=?2",
                params![session.archive, action.query_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| d_err(e.to_string()))?;
        if let Some(spec_str) = stored {
            let spec_val: serde_json::Value =
                serde_json::from_str(&spec_str).map_err(|e| d_err(e.to_string()))?;
            let given_val = serde_json::to_value(query).map_err(|e| d_err(e.to_string()))?;
            if spec_val != given_val {
                return Err(EventsFailure::Invalid(
                    "SubscribeView 传入的查询条件与已登记查询规格不一致".to_string(),
                ));
            }
        }
        self.with_events(session, now, |d| {
            d.subscribe_view(&session.reader(), action)
        })
    }

    pub fn compose_read_view_changes(
        &self,
        session: &SessionPrincipal,
        now: i64,
        action: &ReadViewChanges,
    ) -> Result<crate::events::ChangeBatchResult, EventsFailure> {
        self.with_events(session, now, |d| {
            d.read_view_changes(&session.reader(), action)
        })
    }

    pub fn compose_rebuild_view(
        &self,
        session: &SessionPrincipal,
        now: i64,
        action: &RebuildView,
    ) -> Result<ViewPageResult, EventsFailure> {
        self.with_events(session, now, |d| d.rebuild_view(&session.reader(), action))
    }

    // ---- Delivery (session-verified Access, never Access::owner) ------------

    pub fn compose_delivery_read(
        &self,
        session: &SessionPrincipal,
        input: &handoff::api::delivery::ReadDeliveries,
    ) -> Result<crate::delivery::DeliverySnapshot, ApiError> {
        session.require("read")?;
        let api = DeliveryApi::new(&session.user_id);
        api.read_deliveries(&self.db, &session.delivery_access(), input)
    }

    pub fn compose_delivery_register(
        &mut self,
        session: &SessionPrincipal,
        clock: &dyn crate::delivery::Clock,
        input: &handoff::api::delivery::RegisterDelivery,
    ) -> Result<crate::delivery::RegisterDeliveryOutcome, ApiError> {
        session.require("write")?;
        if session.actor_kind != "user" || session.actor_id != session.user_id {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "Bot 不能登记交付。",
                None,
                &["由本人登记"],
            ));
        }
        let api = DeliveryApi::new(&session.user_id);
        api.register_delivery(&mut self.db, &session.delivery_access(), clock, input)
    }

    pub fn compose_delivery_link_evidence(
        &mut self,
        session: &SessionPrincipal,
        clock: &dyn crate::delivery::Clock,
        source: &dyn crate::delivery::EvidenceSource,
        input: &handoff::api::delivery::LinkEvidence,
    ) -> Result<crate::delivery::LinkEvidenceOutcome, ApiError> {
        session.require("write")?;
        session.require("external_read")?;
        let api = DeliveryApi::new(&session.user_id);
        api.link_evidence(
            &mut self.db,
            &session.delivery_access(),
            clock,
            source,
            input,
        )
    }

    pub fn compose_delivery_decision(
        &mut self,
        session: &SessionPrincipal,
        clock: &dyn crate::delivery::Clock,
        input: &handoff::api::delivery::RecordDecision,
    ) -> Result<crate::delivery::RecordDecisionOutcome, ApiError> {
        session.require("write")?;
        if session.actor_kind != "user" || session.actor_id != session.user_id {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "只有本人可以记录判断，Bot/Director 不得代批。",
                None,
                &["由本人判断"],
            ));
        }
        let api = DeliveryApi::new(&session.user_id);
        api.record_decision(&mut self.db, &session.delivery_access(), clock, input)
    }

    // ---- Materials (files) domain facades (session-bound AccessPort) ----

    pub fn compose_materials_browse_materials(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::BrowseMaterials,
    ) -> crate::materials::PortResult<crate::materials::BrowseView> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.browse_materials(req)
    }

    pub fn compose_materials_register_material(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::RegisterMaterial,
        selections: &dyn crate::materials::SelectionPort,
    ) -> crate::materials::PortResult<crate::materials::RegisterOutcome> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.register_material(req, selections)
    }

    pub fn compose_materials_select_reference(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::SelectReference,
    ) -> crate::materials::PortResult<crate::materials::ReferenceView> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.select_reference(req)
    }

    pub fn compose_materials_remove_reference(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::RemoveReference,
    ) -> crate::materials::PortResult<crate::materials::ReferenceView> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.remove_reference(req)
    }

    pub fn compose_materials_preview_reference(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::PreviewReference,
    ) -> crate::materials::PortResult<crate::materials::PreviewOutcome> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.preview_reference(req)
    }

    pub fn compose_materials_revoke_source(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::RevokeSource,
    ) -> crate::materials::PortResult<crate::materials::RevokeOutcome> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.revoke_source(req)
    }

    pub fn compose_materials_read_git(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::ReadGit,
    ) -> crate::materials::PortResult<crate::materials::GitView> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.read_git(req)
    }

    pub fn compose_materials_preview_git(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::PreviewGit,
    ) -> crate::materials::PortResult<handoff::api::files::GitPlan> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.preview_git(req)
    }

    pub fn compose_materials_submit_git(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::SubmitGit,
        run: &dyn crate::materials::GitRunPort,
    ) -> crate::materials::PortResult<crate::materials::SubmitOutcome> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.submit_git(req, run)
    }

    pub fn compose_materials_disclose_reference(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::DiscloseReference,
        port: &dyn crate::materials::DisclosePort,
    ) -> crate::materials::PortResult<crate::materials::DiscloseOutcome> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.disclose_reference(req, port)
    }

    pub fn compose_materials_inspect_location(
        &self,
        session: &SessionPrincipal,
        now: i64,
        request_key: &str,
        req: &handoff::api::files::InspectLocation,
        scope_grants: &[ScopeGrantFact],
        source_port: Option<&dyn crate::materials::SourceReadPort>,
    ) -> crate::materials::PortResult<crate::materials::LocationOutcome> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let scope = MaterialsScopeAdapter::new(session, scope_grants);
        let project_facts = ProjectFactAdapter {
            db: &self.db,
            session,
        };
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.inspect_location(request_key, req, &scope, source_port, Some(&project_facts))
    }

    pub fn compose_materials_read_material(
        &self,
        session: &SessionPrincipal,
        now: i64,
        request_key: &str,
        req: &handoff::api::files::ReadMaterial,
        scope_grants: &[ScopeGrantFact],
        source_port: Option<&dyn crate::materials::SourceReadPort>,
    ) -> crate::materials::PortResult<crate::materials::ReadOutcome> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let scope = MaterialsScopeAdapter::new(session, scope_grants);
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.read_material(request_key, req, &scope, source_port)
    }

    pub fn compose_materials_inspect_git(
        &self,
        session: &SessionPrincipal,
        now: i64,
        request_key: &str,
        req: &handoff::api::files::InspectGit,
        scope_grants: &[ScopeGrantFact],
        git: Option<&dyn crate::materials::GitReadPort>,
        run: Option<&dyn crate::materials::GitRunPort>,
    ) -> crate::materials::PortResult<crate::materials::InspectOutcome> {
        let access = MaterialsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let scope = MaterialsScopeAdapter::new(session, scope_grants);
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        domain.inspect_git(request_key, req, &scope, git, run)
    }

    // ---- Generation / lifecycle seam --------------------------------------

    /// Advance harness connection generation and the dispatch route generation
    /// together; `port=None` clears local subscription handles without native
    /// unsubscribe (only valid when the native connection is already dead).
    pub fn compose_advance_harness_generation(
        &mut self,
        harness_id: &str,
        route_ref: &str,
        now: &str,
    ) -> Result<(i64, i64), ApiError> {
        let g1 = self.harness_advance_generation(harness_id, None, now)?;
        let g2 = self.execution_advance_route_generation(route_ref)?;
        Ok((g1, g2))
    }

    /// Pure read helper for target route pins using harness's `harness_resolve_target`.
    pub fn compose_resolve_chat_route(
        &self,
        chat: &handoff::api::chat::Chat,
        target: &handoff::api::chat::ChatTarget,
    ) -> Result<handoff::api::harness::SessionRoute, ApiError> {
        let pin = crate::harness::ChatPin::from(chat);
        let tpin = crate::harness::ChatTargetPin::from(target);
        self.harness_resolve_target(&pin, &tpin)
    }
}
