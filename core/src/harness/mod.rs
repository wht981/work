//! Harness domain (module 08, issue #69): capability negotiation, session
//! identity and route previews on the trusted core. Implements the five
//! contract actions of design/api/domains/harness/contract.json —
//! ReadHarness, PreviewSessionRoute, RefreshHarnessCapabilities,
//! InspectNativeSession and SubscribeNativeSession — plus the internal
//! seams #74 uses to wire selection, binding and lifecycle facts from the
//! chat (#66), execution (#70), adapter (#16) and pool (#26) domains.
//!
//! Public wire types come from `handoff::api` (ADR 0009); this module adds
//! no second set of public types, only local compositions for the action
//! results. Errors are `handoff::api::ApiError` with canonical codes; the
//! candidate names from the design (hidden, ambiguous, stale, unsupported,
//! scope_changed, owner_conflict, busy, offline, expired, incomplete,
//! conflict) map onto them per the contract errorMapping.
//!
//! `external_read` operations register their dedup record before any port
//! call, replay identical requestIds from the local record and reject a
//! reused requestId with different parameters. Without a live read grant no
//! port call happens at all.
mod port;
mod store;
#[cfg(test)]
mod tests;
mod time;

mod access;
mod bot;
pub(crate) use bot::bot_model_in_catalog;
pub use bot::BotEnvironment;
mod catalog;
mod claim;
mod discovery;
pub use discovery::{ClientObservation, EnvironmentSnapshot, ModelObservation};
mod environments;
mod inspection;
mod journal;
mod mode;
mod read;
mod refresh;
mod route;
mod selection;
pub use selection::{ModelSelection, SessionChoice, SessionPreview};
mod session;
mod subscriptions;
use access::{ambiguous, hidden, invalid, session_unavailable, stale};
use handoff::api::harness::{
    Harness, HarnessCapabilities, HarnessCapabilitiesChanged, Session, SessionAvailabilityChanged,
    SessionBound, SessionRoute,
};
use handoff::api::ApiError;
pub use port::{
    CatalogPage, CatalogRequest, HarnessPort, InspectRequest, NativeKey, NativeObservation,
    SubscribeRequest,
};
use read::{route_to_public, session_to_public};
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use store::{registry, sessions};

pub const MODE_NEW: &str = "new";
pub const MODE_RESUME: &str = "resume";
pub const MODE_FORK: &str = "fork";

const SESSION_BOUND: &str = "bound";
const SESSION_UNAVAILABLE: &str = "unavailable";
const SESSION_CONFLICT: &str = "conflict";

/// Facts frozen into one trusted selection snapshot (08 scopeId). Booleans
/// stand for conditions the wiring layer verified against peer domains;
/// the core never trusts page-reported identity.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopeFacts {
    pub host_id: String,
    pub root_id: String,
    pub directory_id: String,
    /// Environment is reachable for external reads.
    pub online: bool,
    /// Pool (#26) judged the instance compatible with this harness.
    pub compatible: bool,
    /// The harness registration is established for this profile.
    pub bounded: bool,
    /// The harness can open an independent new native thread.
    pub can_create_independent: bool,
    /// Inspecting a native session is proven free of side effects.
    pub inspect_side_effect_free: bool,
    /// Subscribing neither wakes nor modifies the native thread.
    pub subscribe_side_effect_free: bool,
    /// Disclosure of the approved materials is permitted.
    pub disclose_ok: bool,
    /// Reading the fork source history is permitted.
    pub source_read_ok: bool,
    /// The fork product is provably an independent new thread.
    pub fork_independent_ok: bool,
}

/// One trusted selection snapshot: the 08 scopeId reference.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopeSnapshot {
    pub scope_id: String,
    pub chat_id: String,
    pub harness_id: String,
    pub selection: i64,
    pub generation: i64,
    pub location_id: Option<String>,
}

/// Local read view returned by ReadHarness. Sessions and harnesses the
/// caller has no read grant for are silently excluded (hidden).
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HarnessView {
    pub harnesses: Vec<Harness>,
    pub capabilities: Vec<HarnessCapabilities>,
    pub sessions: Vec<Session>,
    pub limitations: Vec<String>,
}

/// Preview result. A ready verdict carries the immutable SessionRoute; a
/// degraded verdict stays observable through `missing` and `allowed` and
/// persists nothing.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoutePreview {
    pub route: Option<SessionRoute>,
    pub verdict: String,
    pub missing: Vec<String>,
    pub allowed: Vec<String>,
}

/// Refresh result; an incomplete page is a partial result, not an error.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RefreshOutcome {
    pub capabilities: HarnessCapabilities,
    pub replayed: bool,
    pub missing: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InspectionView {
    pub session: Session,
    pub reachable: bool,
    pub history: Vec<String>,
    pub verified_at: String,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubscriptionView {
    pub subscription_id: String,
    pub session_id: String,
    pub until: String,
    pub replayed: bool,
}

/// Events this domain records in the same transaction as the fact change.
#[derive(Clone, Debug, PartialEq)]
pub enum HarnessEvent {
    CapabilitiesChanged(HarnessCapabilitiesChanged),
    SessionBound(SessionBound),
    AvailabilityChanged(SessionAvailabilityChanged),
}

/// Pin of the chat domain's Chat (04) used to verify route ownership.
/// `From<&handoff::api::chat::Chat>` converts the contract record directly;
/// `crate::compose::ChatHarnessAdapter` joins real chat/harness tables.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatPin {
    pub id: String,
    pub revision: i64,
    pub target_revision: i64,
    pub target_id: Option<String>,
    pub location_id: Option<String>,
    pub source_chat_id: Option<String>,
    pub cutoff_message_id: Option<String>,
    pub cutoff_revision: Option<i64>,
}

/// Minimal pin of the chat domain's ChatTarget (04). `routeId` must point
/// at a SessionRoute of the same Chat.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChatTargetPin {
    pub id: String,
    pub chat_id: String,
    pub route_id: String,
    pub options_id: Option<String>,
    pub bot_id: Option<String>,
    pub bot_config_version: Option<i64>,
    pub location_id: Option<String>,
}

impl From<&handoff::api::chat::Chat> for ChatPin {
    fn from(c: &handoff::api::chat::Chat) -> Self {
        Self {
            id: c.id.clone(),
            revision: c.revision,
            target_revision: c.target_revision,
            target_id: c.target_id.clone(),
            location_id: c.location_id.clone(),
            source_chat_id: c.source_chat_id.clone(),
            cutoff_message_id: c.cutoff_message_id.clone(),
            cutoff_revision: c.cutoff_revision,
        }
    }
}

impl From<&handoff::api::chat::ChatTarget> for ChatTargetPin {
    fn from(t: &handoff::api::chat::ChatTarget) -> Self {
        Self {
            id: t.id.clone(),
            chat_id: t.chat_id.clone(),
            route_id: t.route_id.clone(),
            options_id: t.options_id.clone(),
            bot_id: t.bot_id.clone(),
            bot_config_version: t.bot_config_version,
            location_id: t.location_id.clone(),
        }
    }
}

/// A registered read grant (09 territory; minimal seam until #70 lands).
/// External reads are only possible while a live grant covers the
/// harness's (source, account, profile) key.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadGrantInput {
    pub id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub expires_at: String,
}

/// Availability signal observed by trusted wiring (#16/#26/#70).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AvailabilitySignal {
    /// Lost contact or location cannot be verified; also the manual way
    /// out of a conflict after human review.
    Lost,
    /// Ownership evidence contradicts itself; isolate for review.
    Contradictory,
    /// Same identity and scope re-verified; only valid from unavailable.
    Recovered,
}

impl<P, W> crate::Core<P, W> {
    /// Bind a native thread to at most one Chat, atomically. The unique
    /// key is (source, account, profile, native thread) — never Chat. A
    /// second claim on the same key records a conflict on the losing
    /// intent and changes nothing else; the same evidence replayed returns
    /// the existing session.
    pub fn harness_bind_session(
        &mut self,
        intent_id: &str,
        native_thread: &str,
        run_id: &str,
        evidence_ok: bool,
    ) -> Result<Session, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(intent) = sessions::intent(&tx, intent_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(invalid("未知创建意图。"));
        };

        let key = match claim::check(&tx, &intent, native_thread, run_id, evidence_ok)? {
            claim::Claim::Replay(session) => return Ok(session),
            claim::Claim::Conflict(reason) => {
                sessions::intent_set_state(&tx, &intent.id, "conflict", Some(run_id))
                    .map_err(|e| invalid(e.to_string()))?;
                tx.commit().map_err(|e| invalid(e.to_string()))?;

                return Err(session_unavailable(reason));
            }
            claim::Claim::New(key) => key,
        };
        let row = sessions::SessionRow {
            id: store::next_id(&tx, "session", "hsession").map_err(|e| invalid(e.to_string()))?,
            chat_id: intent.chat_id.clone(),
            harness_id: intent.harness_id.clone(),
            revision: 1,
            state: SESSION_BOUND.to_string(),
            source_session_id: intent.source_session_id.clone(),
            cutoff_id: intent.cutoff_id.clone(),
            native_key: Some(key),
        };
        sessions::session_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        sessions::intent_set_state(&tx, &intent.id, "bound", Some(run_id))
            .map_err(|e| invalid(e.to_string()))?;
        let event = SessionBound {
            event_id: store::next_id(&tx, "event", "hevent").map_err(|e| invalid(e.to_string()))?,
            session_id: row.id.clone(),
            chat_id: row.chat_id.clone(),
            harness_id: row.harness_id.clone(),
            run_id: run_id.to_string(),
            revision: 1,
        };
        store::event_insert(
            &tx,
            &store::EventRow {
                event_id: event.event_id.clone(),
                revision: 1,
                kind: "SessionBound".to_string(),
                payload: serde_json::to_string(&event).map_err(|e| invalid(e.to_string()))?,
            },
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(session_to_public(&row))
    }

    /// Resolve a ChatTarget against this domain's routes. Pure local
    /// check, zero external calls: routeId must point at a SessionRoute of
    /// the same Chat, and location must stay consistent.
    pub fn harness_resolve_target(
        &self,
        chat: &ChatPin,
        target: &ChatTargetPin,
    ) -> Result<SessionRoute, ApiError> {
        store::ensure(&self.db).map_err(|e| invalid(e.to_string()))?;
        if chat.id.trim().is_empty() || target.id.trim().is_empty() {
            return Err(invalid("Chat 与目标标识必须非空。"));
        }
        if chat.target_id.as_deref() != Some(target.id.as_str()) || target.chat_id != chat.id {
            return Err(ambiguous("目标不属于当前 Chat，停下。"));
        }
        match (&target.bot_id, &target.bot_config_version) {
            (Some(_), None) | (None, Some(_)) => {
                return Err(invalid("botId 与 botConfigVersion 必须成对出现。"));
            }
            _ => {}
        }
        let Some(route) =
            sessions::route(&self.db, &target.route_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(ambiguous("目标引用的路由不存在，停下。"));
        };
        if route.chat_id != chat.id {
            return Err(ambiguous("routeId 必须指向同一 Chat 的 SessionRoute。"));
        }
        let Some(env) =
            registry::env(&self.db, &route.harness_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        if route.generation != env.generation {
            return Err(stale("路由属于旧连接或实例代次，须重新预览。"));
        }
        let scope = catalog::current_scope(&self.db, &env, &chat.id, &route.scope_id)?;
        let caps = catalog::current_catalog(&self.db, &scope)?;
        if route.selection != scope.selection || route.capabilities_id != caps.id {
            return Err(stale("路由引用的目录已更换，须重新预览。"));
        }
        for (label, a, b) in [
            (
                "Chat.locationId",
                chat.location_id.as_deref(),
                scope.location_id.as_deref(),
            ),
            (
                "ChatTarget.locationId",
                target.location_id.as_deref(),
                scope.location_id.as_deref(),
            ),
        ] {
            if let (Some(a), Some(b)) = (a, b) {
                if a != b {
                    return Err(ambiguous(format!(
                        "{label} 与路由范围不一致，不静默套旧位置。"
                    )));
                }
            }
        }
        Ok(route_to_public(&route))
    }
}
