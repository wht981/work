//! Integration adapters and trusted session-bound entry points for #74.
//!
//! All eight public API modules are registered in `lib.rs` and share one Core
//! SQLite connection and the v4 schema (`core/migrations/004.sql`). External
//! callers never receive or pass a raw `Connection`: they pass a trusted
//! [`SessionPrincipal`] built by the host from a verified session (never
//! deserialized from client IPC) plus explicit narrow ports. Per-domain
//! rollback simply swaps an adapter or stops calling one domain facade without
//! affecting the other domains or desktop IPC v1.

mod chat;
pub mod context;
mod coordination_api;
mod delivery;
mod events;
mod incoming;
mod materials;
mod ports;
mod project;

#[cfg(test)]
mod runtime;
#[cfg(test)]
mod tests;

use crate::chat::ChatAuth;
use crate::coordination;
use crate::delivery::Access;
use crate::delivery::Grant;
use crate::dispatch::DispatchCaller;
use crate::events::Failure as EventsFailure;
use handoff::api::code;
use handoff::api::ApiError;
pub use incoming::{
    chat_event_to_incoming, coordination_event_to_incoming, execution_event_to_incoming,
    project_event_to_incoming,
};
pub use ports::{
    ChatExecAdapter, ChatHarnessAdapter, CoordFactsAdapter, CoordHostInputs, CoreExecutionBridge,
    DeliveryEvidenceAdapter, EventsAccessAdapter, EventsSnapshotsAdapter, MaterialsAccessAdapter,
    MaterialsScopeAdapter, ProjectAccessAdapter, ProjectFactAdapter, ScopeGrantFact,
    TargetCatalogAdapter,
};
use std::collections::BTreeSet;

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
}
