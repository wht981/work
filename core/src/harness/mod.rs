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

use anyhow::Result;
use handoff::api::code;
use handoff::api::harness::{
    Harness, HarnessCapabilities, HarnessCapabilitiesChanged, InspectNativeSession,
    PreviewSessionRoute, ReadHarness, RefreshHarnessCapabilities, Session,
    SessionAvailabilityChanged, SessionBound, SessionRoute, SubscribeNativeSession,
};
use handoff::api::ApiError;
pub use port::{
    CatalogPage, CatalogRequest, HarnessPort, InspectRequest, NativeKey, NativeObservation,
    SubscribeRequest,
};
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use time::parse_rfc3339_millis;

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

fn hidden() -> ApiError {
    ApiError::new(
        code::NOT_PERMITTED,
        "未获读权，不揭示对象是否存在。",
        None,
        &["申请授权", "留在原处消歧"],
    )
}

fn stale(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::REVISION_MISMATCH,
        reason,
        None,
        &["重读当前状态", "基于新修订重试"],
    )
}

fn unsupported(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::CAPABILITY_MISSING,
        reason,
        None,
        &["只读降级", "改选已支持的能力"],
    )
}

fn ambiguous(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::TARGET_MISMATCH,
        reason,
        None,
        &["重读当前目标", "留在原处消歧"],
    )
}

fn invalid(reason: impl Into<String>) -> ApiError {
    ApiError::new(code::INVALID, reason, None, &["按描述符修正报文"])
}

fn expired(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::AUTHORIZATION_EXPIRED,
        reason,
        None,
        &["重新核实并另获批准", "不恢复旧批准"],
    )
}

fn session_unavailable(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::SESSION_UNAVAILABLE,
        reason,
        None,
        &["重查归属", "另选新开或显式交接"],
    )
}

fn outcome_uncertain() -> ApiError {
    ApiError::new(
        code::OUTCOME_UNCERTAIN,
        "上次同标识读取中断，结果未知，禁止重复外调。",
        None,
        &["人工核清原请求", "禁止自动重发"],
    )
}

/// External reads need a live grant over the harness key; an expired or
/// withdrawn grant is told apart from one that never existed, while the
/// object itself stays hidden.
fn require_grant(
    db: &rusqlite::Connection,
    env: &store::EnvRow,
    now_ms: i64,
) -> Result<store::GrantRow, ApiError> {
    match store::grant_effective(db, &env.source_id, &env.account_id, &env.profile_id, now_ms)
        .map_err(|e| invalid(e.to_string()))?
    {
        None => Err(hidden()),
        Some(grant) if grant.revoked => Err(ApiError::new(
            code::AUTHORIZATION_WITHDRAWN,
            "读权已被撤回，停止相关读取。",
            None,
            &["停止相关读写", "仅保留可合法显示的事实"],
        )),
        Some(grant) if passed(now_ms, grant.expires_at_ms) => {
            Err(expired("读权已过有效期，重新核实并另获批准。"))
        }
        Some(grant) => Ok(grant),
    }
}

fn offline() -> ApiError {
    ApiError::new(
        code::TEMPORARILY_UNAVAILABLE,
        "环境离线或不可达，旧缓存只可标时间查看。",
        None,
        &["稍后重读", "保留现场"],
    )
}

/// Deadlines compare as integer UTC epoch milliseconds — never as text,
/// since the same instant can be written with different offsets or
/// fractional seconds. `now >= deadline` means the deadline has passed
/// (design: 截止时刻前生效).
fn passed(now_ms: i64, deadline_ms: i64) -> bool {
    now_ms >= deadline_ms
}

/// Every caller-supplied `now` must be a strict RFC 3339 timestamp;
/// anything else fails closed instead of being compared as text.
fn parse_now(now: &str) -> Result<i64, ApiError> {
    parse_rfc3339_millis(now).ok_or_else(|| invalid("调用方时间必须是合法 RFC3339 时间戳。"))
}

/// Canonical dedup fingerprint: object keys sort recursively, so the same
/// logical parameters fingerprint identically no matter which field order
/// the caller's serializer happened to emit, and different parameters
/// always fingerprint differently (arrays keep their semantic order).
fn fingerprint(value: &impl Serialize) -> Result<String, ApiError> {
    fn canonical(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => {
                let mut entries: Vec<(&String, &serde_json::Value)> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                entries
                    .into_iter()
                    .map(|(key, value)| (key.clone(), canonical(value)))
                    .collect::<serde_json::Map<String, serde_json::Value>>()
                    .into()
            }
            serde_json::Value::Array(items) => {
                items.iter().map(canonical).collect::<Vec<_>>().into()
            }
            other => other.clone(),
        }
    }
    let value = serde_json::to_value(value).map_err(|e| invalid(e.to_string()))?;
    serde_json::to_string(&canonical(&value)).map_err(|e| invalid(e.to_string()))
}

fn env_to_public(row: &store::EnvRow) -> Harness {
    Harness {
        id: row.id.clone(),
        revision: row.revision,
        display_name: row.display_name.clone(),
        source_id: row.source_id.clone(),
        account_id: row.account_id.clone(),
        profile_id: row.profile_id.clone(),
        client_version: row.client_version.clone(),
        protocol_version: row.protocol_version.clone(),
    }
}

fn caps_to_public(row: &store::CapsRow) -> HarnessCapabilities {
    HarnessCapabilities {
        id: row.id.clone(),
        revision: row.revision,
        harness_id: row.harness_id.clone(),
        scope_id: row.scope_id.clone(),
        observed_at: row.observed_at.clone(),
        expires_at: row.expires_at.clone(),
        complete: row.complete,
        model_ids: row.model_ids.clone(),
        actions: row.actions.clone(),
        evidence_id: row.evidence_id.clone(),
    }
}

fn session_to_public(row: &store::SessionRow) -> Session {
    Session {
        id: row.id.clone(),
        chat_id: row.chat_id.clone(),
        harness_id: row.harness_id.clone(),
        revision: row.revision,
        state: row.state.clone(),
        source_session_id: row.source_session_id.clone(),
        cutoff_id: row.cutoff_id.clone(),
    }
}

fn route_to_public(row: &store::RouteRow) -> SessionRoute {
    SessionRoute {
        id: row.id.clone(),
        chat_id: row.chat_id.clone(),
        harness_id: row.harness_id.clone(),
        mode: row.mode.clone(),
        selection: row.selection,
        scope_id: row.scope_id.clone(),
        capabilities_id: row.capabilities_id.clone(),
        model_id: row.model_id.clone(),
        session_id: row.session_id.clone(),
        source_session_id: row.source_session_id.clone(),
        cutoff_id: row.cutoff_id.clone(),
        material_ids: row.material_ids.clone(),
        differences: row.differences.clone(),
    }
}

/// The scope identity a catalog response must echo.
fn scope_key(scope: &store::ScopeRow) -> String {
    serde_json::json!({
        "scopeId": scope.id,
        "chatId": scope.chat_id,
        "harnessId": scope.harness_id,
        "selection": scope.selection,
        "generation": scope.generation,
        "facts": serde_json::from_str::<serde_json::Value>(&scope.facts).unwrap_or_default(),
    })
    .to_string()
}

impl<P, W> crate::Core<P, W> {
    /// Register or re-register a harness. A new (source, account, profile)
    /// key is a new record; re-registration with the same id bumps the
    /// revision only when client/protocol versions change, and requires the
    /// caller's expected revision to match. Re-registration never moves an
    /// old record to a different account or profile.
    pub fn harness_register(
        &mut self,
        harness: &Harness,
        expected_revision: Option<i64>,
    ) -> Result<Harness, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(format!("存储不可用：{e}")))?;
        store::ensure(&tx).map_err(|e| invalid(format!("存储初始化失败：{e}")))?;
        if harness.id.trim().is_empty()
            || harness.source_id.trim().is_empty()
            || harness.account_id.trim().is_empty()
            || harness.profile_id.trim().is_empty()
        {
            return Err(invalid("Harness 的 id、来源、账户与档案都必须非空。"));
        }
        let existing = store::env(&tx, &harness.id).map_err(|e| invalid(e.to_string()))?;
        let row = match (existing, expected_revision) {
            (Some(old), expected) => {
                if let Some(exp) = expected {
                    if exp != old.revision {
                        return Err(stale(format!(
                            "预期修订 {exp} 与当前修订 {} 不一致。",
                            old.revision
                        )));
                    }
                }
                if old.source_id != harness.source_id
                    || old.account_id != harness.account_id
                    || old.profile_id != harness.profile_id
                {
                    return Err(ambiguous("换账号或档案必须另行登记，不能把旧记录改属。"));
                }
                let changed = old.client_version != harness.client_version
                    || old.protocol_version != harness.protocol_version
                    || old.display_name != harness.display_name;
                let row = store::EnvRow {
                    revision: old.revision + i64::from(changed),
                    display_name: harness.display_name.clone(),
                    client_version: harness.client_version.clone(),
                    protocol_version: harness.protocol_version.clone(),
                    ..old
                };
                tx.execute(
                    "UPDATE harness_env SET revision=?, display_name=?, client_version=?, protocol_version=? WHERE id=?",
                    rusqlite::params![
                        row.revision,
                        row.display_name,
                        row.client_version,
                        row.protocol_version,
                        row.id
                    ],
                )
                .map_err(|e| invalid(e.to_string()))?;
                row
            }
            (None, _) => {
                let row = store::EnvRow {
                    id: harness.id.clone(),
                    revision: 1,
                    display_name: harness.display_name.clone(),
                    source_id: harness.source_id.clone(),
                    account_id: harness.account_id.clone(),
                    profile_id: harness.profile_id.clone(),
                    client_version: harness.client_version.clone(),
                    protocol_version: harness.protocol_version.clone(),
                    generation: 1,
                };
                store::env_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
                row
            }
        };
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(env_to_public(&row))
    }

    /// Register a read grant (minimal 09 seam; #70 replaces the issuer).
    pub fn harness_register_read_grant(&mut self, grant: &ReadGrantInput) -> Result<(), ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        if grant.id.trim().is_empty() {
            return Err(invalid("读权登记标识必须非空。"));
        }
        let expires_at_ms = parse_rfc3339_millis(&grant.expires_at)
            .ok_or_else(|| invalid("读权有效期必须是合法 RFC3339 时间戳。"))?;
        store::grant_insert(
            &tx,
            &store::GrantRow {
                id: grant.id.clone(),
                source_id: grant.source_id.clone(),
                account_id: grant.account_id.clone(),
                profile_id: grant.profile_id.clone(),
                expires_at: grant.expires_at.clone(),
                expires_at_ms,
                revoked: false,
                revision: 1,
            },
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(())
    }

    /// Withdraw a read grant. Later external reads make zero port calls.
    pub fn harness_revoke_read_grant(&mut self, grant_id: &str) -> Result<(), ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        store::grant_revoke(&tx, grant_id).map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(())
    }

    /// Withdraw all read grants for one `(source, account, profile)` subject
    /// across both mirrored read-grant tables in one transaction.
    pub fn harness_revoke_read_grants_for_subject(
        &mut self,
        source_id: &str,
        account_id: &str,
        profile_id: &str,
    ) -> Result<usize, ApiError> {
        if source_id.trim().is_empty()
            || account_id.trim().is_empty()
            || profile_id.trim().is_empty()
        {
            return Err(invalid("读权主体标识必须非空。"));
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let n = store::grant_revoke_subject(&tx, source_id, account_id, profile_id)
            .map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(n)
    }

    /// Freeze one trusted selection snapshot. Every selection, change of
    /// target or window reopen takes a new sequence number.
    pub fn harness_select_scope(
        &mut self,
        chat_id: &str,
        harness_id: &str,
        location_id: Option<String>,
        facts: ScopeFacts,
    ) -> Result<ScopeSnapshot, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let env = store::env(&tx, harness_id).map_err(|e| invalid(e.to_string()))?;
        let Some(env) = env else {
            return Err(hidden());
        };
        let selection = store::scope_latest(&tx, chat_id)
            .map_err(|e| invalid(e.to_string()))?
            .map(|s| s.selection + 1)
            .unwrap_or(1);
        let row = store::ScopeRow {
            id: store::next_id(&tx, "scope", "hscope").map_err(|e| invalid(e.to_string()))?,
            chat_id: chat_id.to_string(),
            harness_id: harness_id.to_string(),
            selection,
            generation: env.generation,
            location_id,
            facts: serde_json::to_string(&facts).map_err(|e| invalid(e.to_string()))?,
        };
        store::scope_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(ScopeSnapshot {
            scope_id: row.id,
            chat_id: row.chat_id,
            harness_id: row.harness_id,
            selection: row.selection,
            generation: row.generation,
            location_id: row.location_id,
        })
    }

    /// A connection or native instance generation ended. Old-generation
    /// capability snapshots, routes and subscription handles stop being
    /// usable as a basis for anything; active subscriptions stop without
    /// auto-resubscribing.
    pub fn harness_advance_generation(
        &mut self,
        harness_id: &str,
        port: Option<&mut dyn HarnessPort>,
        _now: &str,
    ) -> Result<i64, ApiError> {
        let mut released: Vec<String> = Vec::new();
        let generation = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| invalid(e.to_string()))?;
            store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
            let Some(env) = store::env(&tx, harness_id).map_err(|e| invalid(e.to_string()))? else {
                return Err(hidden());
            };
            let generation = env.generation + 1;
            tx.execute(
                "UPDATE harness_env SET generation=? WHERE id=?",
                rusqlite::params![generation, harness_id],
            )
            .map_err(|e| invalid(e.to_string()))?;
            for sub in store::subscriptions_of_harness(&tx, harness_id)
                .map_err(|e| invalid(e.to_string()))?
            {
                store::subscription_set_state_clear_handle(&tx, &sub.id, "stopped")
                    .map_err(|e| invalid(e.to_string()))?;
                if let Some(handle) = sub.handle {
                    released.push(handle);
                }
            }
            if let Some(caps) =
                store::caps_latest(&tx, harness_id).map_err(|e| invalid(e.to_string()))?
            {
                let payload = HarnessCapabilitiesChanged {
                    event_id: store::next_id(&tx, "event", "hevent")
                        .map_err(|e| invalid(e.to_string()))?,
                    harness_id: harness_id.to_string(),
                    scope_id: caps.scope_id.clone(),
                    revision: caps.revision,
                    reason: "generation".to_string(),
                };
                store::event_insert(
                    &tx,
                    &store::EventRow {
                        event_id: payload.event_id.clone(),
                        revision: caps.revision,
                        kind: "HarnessCapabilitiesChanged".to_string(),
                        payload: serde_json::to_string(&payload)
                            .map_err(|e| invalid(e.to_string()))?,
                    },
                )
                .map_err(|e| invalid(e.to_string()))?;
            }
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            generation
        };
        if let Some(port) = port {
            for handle in released {
                port.unsubscribe(&handle);
            }
        }
        Ok(generation)
    }

    /// Register one creation or fork intent (called by the execution
    /// domain when it commits a Run; unique intent per logical step).
    pub fn harness_register_intent(
        &mut self,
        chat_id: &str,
        harness_id: &str,
        mode: &str,
        source_session_id: Option<&str>,
        cutoff_id: Option<&str>,
        scope_id: &str,
        run_id: Option<&str>,
    ) -> Result<String, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        if store::env(&tx, harness_id)
            .map_err(|e| invalid(e.to_string()))?
            .is_none()
        {
            return Err(hidden());
        }
        match mode {
            MODE_NEW => {
                if source_session_id.is_some() || cutoff_id.is_some() {
                    return Err(invalid("new 意图不带源 Session 与截止点。"));
                }
            }
            MODE_FORK => {
                if source_session_id.is_none() || cutoff_id.is_none() {
                    return Err(invalid("fork 意图必须成对给出源 Session 与截止点。"));
                }
            }
            _ => return Err(invalid(format!("未知意图方式 {mode}。"))),
        }
        let row = store::IntentRow {
            id: store::next_id(&tx, "intent", "hintent").map_err(|e| invalid(e.to_string()))?,
            chat_id: chat_id.to_string(),
            harness_id: harness_id.to_string(),
            mode: mode.to_string(),
            source_session_id: source_session_id.map(str::to_string),
            cutoff_id: cutoff_id.map(str::to_string),
            scope_id: scope_id.to_string(),
            run_id: run_id.map(str::to_string),
            state: "pending".to_string(),
        };
        store::intent_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(row.id)
    }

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
        let Some(intent) = store::intent(&tx, intent_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(invalid("未知创建意图。"));
        };
        let Some(env) = store::env(&tx, &intent.harness_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        let key = NativeKey {
            source_id: env.source_id.clone(),
            account_id: env.account_id.clone(),
            profile_id: env.profile_id.clone(),
            native_thread: native_thread.to_string(),
        }
        .encode();
        match intent.state.as_str() {
            "bound" => {
                // Replay: identical evidence returns the recorded session.
                if intent.run_id.as_deref().is_some_and(|r| r != run_id) {
                    return Err(ApiError::new(
                        code::REQUEST_MISMATCH,
                        "原生绑定回报的 Run 与意图登记 Run 不一致。",
                        None,
                        &["沿用原 Run", "人工核清"],
                    ));
                }
                let existing =
                    store::session_by_native_key(&tx, &key).map_err(|e| invalid(e.to_string()))?;
                return match existing {
                    Some(row) if row.chat_id == intent.chat_id => Ok(session_to_public(&row)),
                    _ => Err(ApiError::new(
                        code::REQUEST_MISMATCH,
                        "同一意图回报了不同的原生身份。",
                        None,
                        &["沿用原证据", "人工核清"],
                    )),
                };
            }
            "conflict" => {
                return Err(session_unavailable("该意图的归属证据已冲突，隔离待核实。"));
            }
            "pending" => {
                if intent
                    .run_id
                    .as_deref()
                    .is_some_and(|expected| expected != run_id)
                {
                    return Err(ApiError::new(
                        code::TARGET_MISMATCH,
                        "原生绑定回报的 Run 与登记意图冻结的 Run 不一致。",
                        None,
                        &["核对原 Run", "不覆盖意图归属"],
                    ));
                }
            }
            other => return Err(invalid(format!("意图状态 {other} 不可绑定。"))),
        }
        // Aliases of one (source, account, profile) key must be normalized
        // before binding; independence cannot be assumed from a label.
        let canonical = store::env_canonical(&tx, &env.source_id, &env.account_id, &env.profile_id)
            .map_err(|e| invalid(e.to_string()))?;
        if canonical.map(|c| c.id) != Some(env.id.clone()) {
            store::intent_set_state(&tx, &intent.id, "conflict", Some(run_id))
                .map_err(|e| invalid(e.to_string()))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(session_unavailable(
                "同一来源的别名登记不能证明来源独立，禁止绑定。",
            ));
        }
        if !evidence_ok || native_thread.trim().is_empty() {
            return Err(ambiguous("原生回报无法证明对应创建意图且确为独立新线程。"));
        }
        if let Some(_taken) =
            store::session_by_native_key(&tx, &key).map_err(|e| invalid(e.to_string()))?
        {
            store::intent_set_state(&tx, &intent.id, "conflict", Some(run_id))
                .map_err(|e| invalid(e.to_string()))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(session_unavailable(
                "该原生线程已有归属，新申请撞键不夺走已知归属。",
            ));
        }
        let row = store::SessionRow {
            id: store::next_id(&tx, "session", "hsession").map_err(|e| invalid(e.to_string()))?,
            chat_id: intent.chat_id.clone(),
            harness_id: intent.harness_id.clone(),
            revision: 1,
            state: SESSION_BOUND.to_string(),
            source_session_id: intent.source_session_id.clone(),
            cutoff_id: intent.cutoff_id.clone(),
            native_key: Some(key),
        };
        store::session_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        store::intent_set_state(&tx, &intent.id, "bound", Some(run_id))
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

    /// Record an availability signal for a bound session, atomically with
    /// its SessionAvailabilityChanged event.
    pub fn harness_note_availability(
        &mut self,
        session_id: &str,
        signal: AvailabilitySignal,
        evidence_ok: bool,
    ) -> Result<Session, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(row) = store::session(&tx, session_id).map_err(|e| invalid(e.to_string()))? else {
            return Err(hidden());
        };
        let next = match (signal, row.state.as_str()) {
            (AvailabilitySignal::Lost, SESSION_BOUND | SESSION_CONFLICT) => SESSION_UNAVAILABLE,
            (AvailabilitySignal::Lost, SESSION_UNAVAILABLE) => {
                return Ok(session_to_public(&row));
            }
            (AvailabilitySignal::Contradictory, SESSION_BOUND | SESSION_UNAVAILABLE) => {
                SESSION_CONFLICT
            }
            (AvailabilitySignal::Contradictory, SESSION_CONFLICT) => {
                return Ok(session_to_public(&row));
            }
            (AvailabilitySignal::Recovered, SESSION_UNAVAILABLE) if evidence_ok => SESSION_BOUND,
            (AvailabilitySignal::Recovered, SESSION_UNAVAILABLE) => {
                return Err(ambiguous("恢复归属需要同身份与同范围的可核实证据。"));
            }
            (AvailabilitySignal::Recovered, SESSION_CONFLICT) => {
                return Err(session_unavailable(
                    "归属冲突须人工核清后才能恢复，不能自动复原。",
                ));
            }
            (AvailabilitySignal::Recovered, SESSION_BOUND) => {
                return Ok(session_to_public(&row));
            }
            _ => return Err(invalid("未知的可用性状态迁移。")),
        };
        let revision = row.revision + 1;
        store::session_set_state(&tx, &row.id, next, revision)
            .map_err(|e| invalid(e.to_string()))?;
        let event = SessionAvailabilityChanged {
            event_id: store::next_id(&tx, "event", "hevent").map_err(|e| invalid(e.to_string()))?,
            session_id: row.id.clone(),
            revision,
            state: next.to_string(),
        };
        store::event_insert(
            &tx,
            &store::EventRow {
                event_id: event.event_id.clone(),
                revision,
                kind: "SessionAvailabilityChanged".to_string(),
                payload: serde_json::to_string(&event).map_err(|e| invalid(e.to_string()))?,
            },
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        let row = store::session(&self.db, session_id)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(|| invalid("Session 丢失。"))?;
        Ok(session_to_public(&row))
    }

    /// Record that a native thread's logical write lock is held (09/10
    /// territory; preview reports it as busy).
    pub fn harness_note_writer(
        &mut self,
        session_id: &str,
        request_id: &str,
    ) -> Result<(), ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(row) = store::session(&tx, session_id).map_err(|e| invalid(e.to_string()))? else {
            return Err(hidden());
        };
        let Some(key) = row.native_key else {
            return Err(invalid("未绑定 Session 没有写权键。"));
        };
        store::writer_set(&tx, &key, request_id).map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(())
    }

    pub fn harness_clear_writer(&mut self, session_id: &str) -> Result<(), ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(row) = store::session(&tx, session_id).map_err(|e| invalid(e.to_string()))? else {
            return Err(hidden());
        };
        if let Some(key) = row.native_key {
            store::writer_clear(&tx, &key).map_err(|e| invalid(e.to_string()))?;
        }
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(())
    }

    /// ReadHarness (read/read): local view only, never a port call.
    pub fn harness_read(&self, now: &str, req: &ReadHarness) -> Result<HarnessView, ApiError> {
        let now_ms = parse_now(now)?;
        store::ensure(&self.db).map_err(|e| invalid(e.to_string()))?;
        let mut harnesses = Vec::new();
        let mut capabilities = Vec::new();
        let mut sessions = Vec::new();
        let mut limitations = Vec::new();

        let grant_for_env = |env: &store::EnvRow| -> Result<bool, ApiError> {
            Ok(store::grant_for(
                &self.db,
                &env.source_id,
                &env.account_id,
                &env.profile_id,
                now_ms,
            )
            .map_err(|e| invalid(e.to_string()))?
            .is_some())
        };

        if let Some(harness_id) = &req.harness_id {
            let Some(env) = store::env(&self.db, harness_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(ambiguous("无法确认所指定的环境，留在原处消歧。"));
            };
            if !grant_for_env(&env)? {
                return Err(hidden());
            }
            let canonical =
                store::env_canonical(&self.db, &env.source_id, &env.account_id, &env.profile_id)
                    .map_err(|e| invalid(e.to_string()))?;
            if canonical.map(|c| c.id) != Some(env.id.clone()) {
                return Err(ambiguous("同一来源存在多个登记，须先归一后才能辨认。"));
            }
        }

        let chat_sessions =
            store::sessions_for_chat(&self.db, &req.chat_id).map_err(|e| invalid(e.to_string()))?;
        let mut visible: Vec<(store::SessionRow, store::EnvRow)> = Vec::new();
        for session in chat_sessions {
            let Some(env) =
                store::env(&self.db, &session.harness_id).map_err(|e| invalid(e.to_string()))?
            else {
                continue;
            };
            if grant_for_env(&env)? {
                visible.push((session, env));
            }
        }

        if let Some(session_id) = &req.session_id {
            let found = visible.iter().any(|(s, _)| &s.id == session_id);
            if !found {
                // 不揭示该 Session 不存在、属于其他 Chat 或未获读权。
                return Err(ambiguous("无法确认所指定的上下文，留在原处消歧。"));
            }
        }

        for (session, env) in &visible {
            if req.harness_id.as_ref().is_some_and(|h| h != &env.id)
                || req.session_id.as_ref().is_some_and(|s| s != &session.id)
            {
                continue;
            }
            if !harnesses.iter().any(|h: &Harness| h.id == env.id) {
                harnesses.push(env_to_public(env));
            }
            sessions.push(session_to_public(session));
            if session.state != SESSION_BOUND {
                limitations.push(format!(
                    "Session {} 当前为 {}，不可接续。",
                    session.id, session.state
                ));
            }
            if let Some(key) = &session.native_key {
                if store::writer_held(&self.db, key).map_err(|e| invalid(e.to_string()))? {
                    limitations.push(format!("Session {} 有写入未结束。", session.id));
                }
            }
            if let Some(caps) =
                store::caps_latest(&self.db, &env.id).map_err(|e| invalid(e.to_string()))?
            {
                if !capabilities
                    .iter()
                    .any(|c: &HarnessCapabilities| c.id == caps.id)
                {
                    if passed(now_ms, caps.expires_at_ms) {
                        limitations.push(format!(
                            "环境 {} 的能力目录已于 {} 过期，只可标时间查看。",
                            env.display_name, caps.expires_at
                        ));
                    }
                    if !caps.complete {
                        limitations.push(format!(
                            "环境 {} 的能力目录不完整：{}。",
                            env.display_name,
                            caps.missing.clone().unwrap_or_else(|| "缺页".to_string())
                        ));
                    }
                    if caps.generation != env.generation {
                        limitations.push(format!(
                            "环境 {} 的能力目录属于旧代次，须重新核实。",
                            env.display_name
                        ));
                    }
                    capabilities.push(caps_to_public(&caps));
                }
            } else {
                limitations.push(format!(
                    "环境 {} 的能力目录未知，待核实。",
                    env.display_name
                ));
            }
        }
        Ok(HarnessView {
            harnesses,
            capabilities,
            sessions,
            limitations,
        })
    }

    /// PreviewSessionRoute (read/read): validate the frozen basis and
    /// persist an immutable route on success. Rejections change nothing
    /// and make no external call.
    pub fn harness_preview_route(
        &mut self,
        now: &str,
        req: &PreviewSessionRoute,
    ) -> Result<RoutePreview, ApiError> {
        let now_ms = parse_now(now)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(env) = store::env(&tx, &req.harness_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        let grant = require_grant(&tx, &env, now_ms);
        if grant.is_err() {
            return Err(grant.err().unwrap_or_else(hidden));
        }

        // Field-combination validity per mode.
        match req.mode.as_str() {
            MODE_NEW => {
                if req.session_id.is_some()
                    || req.source_session_id.is_some()
                    || req.cutoff_id.is_some()
                {
                    return Err(invalid("new 方式不带目标 Session、源 Session 或截止点。"));
                }
            }
            MODE_RESUME => {
                if req.session_id.is_none() {
                    return Err(ApiError::new(
                        code::TARGET_MISSING,
                        "resume 方式必须给出目标 sessionId。",
                        None,
                        &["先明确目标再提交"],
                    ));
                }
                if req.source_session_id.is_some() || req.cutoff_id.is_some() {
                    return Err(invalid("resume 方式不带源 Session 或截止点。"));
                }
            }
            MODE_FORK => {
                if req.session_id.is_some() {
                    return Err(invalid("fork 方式不带目标 sessionId。"));
                }
                if req.source_session_id.is_none() || req.cutoff_id.is_none() {
                    return Err(ApiError::new(
                        code::TARGET_MISSING,
                        "fork 方式必须成对给出 sourceSessionId 与 cutoffId。",
                        None,
                        &["先明确目标再提交"],
                    ));
                }
            }
            other => return Err(invalid(format!("未知预览方式 {other}。"))),
        }

        // Scope and selection must be the current frozen basis.
        let Some(scope) = store::scope(&tx, &req.scope_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(stale("预览依据不存在或已失效，重读或重定位。"));
        };
        let latest = store::scope_latest(&tx, &req.chat_id).map_err(|e| invalid(e.to_string()))?;
        if scope.chat_id != req.chat_id
            || scope.harness_id != req.harness_id
            || scope.selection != req.selection
            || scope.generation != env.generation
            || latest.map(|l| l.selection) != Some(scope.selection)
        {
            return Err(stale("预览依据或选择序号已过期，重读或重定位。"));
        }
        let facts: ScopeFacts =
            serde_json::from_str(&scope.facts).map_err(|e| invalid(e.to_string()))?;

        // Capability snapshot: current generation, complete and unexpired.
        let Some(caps) = store::caps_current(&tx, &req.harness_id, &req.scope_id)
            .map_err(|e| invalid(e.to_string()))?
            .filter(|c| c.generation == env.generation)
        else {
            return Err(unsupported("能力目录未知，先刷新目录再预览。"));
        };
        if passed(now_ms, caps.expires_at_ms) {
            return Err(expired(format!(
                "能力目录已于 {} 过期，不能猜默认。",
                caps.expires_at
            )));
        }
        if !caps.complete {
            return Err(unsupported(format!(
                "能力目录不完整：{}。",
                caps.missing.clone().unwrap_or_else(|| "缺页".to_string())
            )));
        }
        if !facts.compatible || !facts.bounded {
            return Err(unsupported("环境实例与登记不兼容或宿主不可约束。"));
        }

        let mut missing: Vec<String> = Vec::new();
        let mut differences: Vec<String> = vec![format!("recipient:{}", env.display_name)];
        match req.mode.as_str() {
            MODE_NEW => {
                if !caps.actions.iter().any(|a| a == MODE_NEW) || !facts.can_create_independent {
                    return Err(unsupported("当前环境不能证明可独立新开原生线程。"));
                }
                differences.push("history:fresh".to_string());
                if !req.material_ids.is_empty() {
                    if !facts.disclose_ok {
                        return Err(unsupported("带材料的新开需要先验证披露许可与独立身份。"));
                    }
                    differences.push(format!("disclosure:materials:{}", req.material_ids.len()));
                }
            }
            MODE_RESUME => {
                let session_id = req.session_id.clone().unwrap_or_default();
                let Some(session) =
                    store::session(&tx, &session_id).map_err(|e| invalid(e.to_string()))?
                else {
                    return Err(ambiguous("无法确认所指定的上下文，留在原处消歧。"));
                };
                if session.chat_id != req.chat_id {
                    return Err(session_unavailable(
                        "Session 归属其他 Chat，重查归属或另选方式。",
                    ));
                }
                if session.harness_id != req.harness_id {
                    return Err(ambiguous("Session 的环境身份与所选不符。"));
                }
                if session.state != SESSION_BOUND {
                    return Err(session_unavailable(format!(
                        "Session 当前为 {}，不可接续。",
                        session.state
                    )));
                }
                if !caps.actions.iter().any(|a| a == MODE_RESUME) {
                    return Err(unsupported("当前能力目录不支持接续。"));
                }
                if let Some(key) = &session.native_key {
                    if store::writer_held(&tx, key).map_err(|e| invalid(e.to_string()))? {
                        return Err(ApiError::new(
                            code::WRITE_LOCK_HELD,
                            "目标线程有写入未结束。",
                            None,
                            &["等待或另选目标", "不重发"],
                        ));
                    }
                }
                differences.push(format!("history:continue:{}", session.id));
            }
            MODE_FORK => {
                let source_id = req.source_session_id.clone().unwrap_or_default();
                let Some(source) =
                    store::session(&tx, &source_id).map_err(|e| invalid(e.to_string()))?
                else {
                    return Err(ambiguous("无法确认源上下文，留在原处消歧。"));
                };
                let Some(source_env) =
                    store::env(&tx, &source.harness_id).map_err(|e| invalid(e.to_string()))?
                else {
                    return Err(hidden());
                };
                if store::grant_for(
                    &tx,
                    &source_env.source_id,
                    &source_env.account_id,
                    &source_env.profile_id,
                    now_ms,
                )
                .map_err(|e| invalid(e.to_string()))?
                .is_none()
                {
                    return Err(hidden());
                }
                if source.chat_id == req.chat_id {
                    return Err(ambiguous("分叉目标必须是另一个 Chat。"));
                }
                if source.state != SESSION_BOUND {
                    return Err(session_unavailable(format!(
                        "源 Session 当前为 {}，不能作为分叉依据。",
                        source.state
                    )));
                }
                if !caps.actions.iter().any(|a| a == MODE_FORK)
                    || !facts.source_read_ok
                    || !facts.fork_independent_ok
                {
                    return Err(unsupported(
                        "不能核实分叉前缀、披露或独立新身份，停止分叉，另选空白或最小交接。",
                    ));
                }
                if !req.material_ids.is_empty() && !facts.disclose_ok {
                    return Err(unsupported("带材料的分叉需要先验证披露许可。"));
                }
                differences.push(format!(
                    "history:prefix:{}",
                    req.cutoff_id.clone().unwrap_or_default()
                ));
                differences.push("disclosure:approved-prefix".to_string());
            }
            _ => unreachable!(),
        }

        // Model: never inferred; an absent model degrades observably.
        match &req.model_id {
            Some(model) => {
                if !caps.model_ids.contains(model) {
                    return Err(unsupported(format!(
                        "模型 {model} 不在当前有效集合内，同名环境不继承批准。"
                    )));
                }
            }
            None => {
                missing.push("modelId".to_string());
                let allowed = allowed_actions(&caps.actions, &facts);
                return Ok(RoutePreview {
                    route: None,
                    verdict: "degraded".to_string(),
                    missing,
                    allowed,
                });
            }
        }

        let route = store::RouteRow {
            id: store::next_id(&tx, "route", "hroute").map_err(|e| invalid(e.to_string()))?,
            chat_id: req.chat_id.clone(),
            harness_id: req.harness_id.clone(),
            mode: req.mode.clone(),
            selection: req.selection,
            scope_id: req.scope_id.clone(),
            capabilities_id: caps.id.clone(),
            generation: env.generation,
            model_id: req.model_id.clone(),
            session_id: req.session_id.clone(),
            source_session_id: req.source_session_id.clone(),
            cutoff_id: req.cutoff_id.clone(),
            material_ids: req.material_ids.clone(),
            differences,
        };
        store::route_insert(&tx, &route).map_err(|e| invalid(e.to_string()))?;
        let allowed = allowed_actions(&caps.actions, &facts);
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(RoutePreview {
            route: Some(route_to_public(&route)),
            verdict: "ready".to_string(),
            missing,
            allowed,
        })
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
            store::route(&self.db, &target.route_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(ambiguous("目标引用的路由不存在，停下。"));
        };
        if route.chat_id != chat.id {
            return Err(ambiguous("routeId 必须指向同一 Chat 的 SessionRoute。"));
        }
        let Some(env) =
            store::env(&self.db, &route.harness_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        if route.generation != env.generation {
            return Err(stale("路由属于旧连接或实例代次，须重新预览。"));
        }
        let Some(scope) =
            store::scope(&self.db, &route.scope_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(stale("路由的范围快照已失效。"));
        };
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

    /// RefreshHarnessCapabilities (query/external_read). The dedup record
    /// is committed before the port call; replays serve the recorded
    /// result without a new call. Late, drifted or older-revision
    /// responses are dropped with zero side effects and never roll back or
    /// re-enable an older catalog.
    pub fn harness_refresh_capabilities(
        &mut self,
        port: &mut dyn HarnessPort,
        now: &str,
        req: &RefreshHarnessCapabilities,
    ) -> Result<RefreshOutcome, ApiError> {
        // Gate phase: grant first, then the dedup conflict/replay check,
        // then scope currency. The pending dedup record is the last step
        // before commit — no external call happens before it exists.
        let now_ms = parse_now(now)?;
        let (env, scope) = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| invalid(e.to_string()))?;
            store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
            let Some(env) = store::env(&tx, &req.harness_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(hidden());
            };
            require_grant(&tx, &env, now_ms)?;
            let params = fingerprint(req)?;
            match dedup_lookup(&tx, &req.request_id, "RefreshHarnessCapabilities", &params)? {
                Some(Dedup::Replay(outcome)) => {
                    tx.commit().map_err(|e| invalid(e.to_string()))?;
                    return self.replay_refresh(&outcome);
                }
                Some(Dedup::Pending) => {
                    tx.commit().map_err(|e| invalid(e.to_string()))?;
                    return Err(outcome_uncertain());
                }
                None => {}
            }
            let Some(scope) =
                store::scope(&tx, &req.scope_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(stale("刷新的范围快照不存在或已失效。"));
            };
            let latest =
                store::scope_latest(&tx, &scope.chat_id).map_err(|e| invalid(e.to_string()))?;
            if scope.harness_id != req.harness_id
                || scope.selection != req.selection
                || scope.generation != env.generation
                || latest.map(|l| l.selection) != Some(scope.selection)
            {
                return Err(stale("刷新依据或选择序号已过期，重读或重定位。"));
            }
            let facts: ScopeFacts =
                serde_json::from_str(&scope.facts).map_err(|e| invalid(e.to_string()))?;
            if !facts.online {
                return Err(offline());
            }
            if !facts.compatible || !facts.bounded {
                return Err(unsupported("环境实例与登记不兼容或宿主不可约束。"));
            }
            dedup_register(&tx, &req.request_id, "RefreshHarnessCapabilities", &params)?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            (env, scope)
        };

        let page = port.read_catalog(&CatalogRequest {
            source_id: env.source_id.clone(),
            account_id: env.account_id.clone(),
            profile_id: env.profile_id.clone(),
            scope_key: scope_key(&scope),
            generation: env.generation,
            selection: req.selection,
        });

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let Some(page) = page else {
            let err = offline();
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        };
        // Late or wrong-generation responses are dropped without touching
        // the current catalog; a lower revision never rolls back a newer
        // accepted snapshot.
        let current = store::caps_current(&tx, &req.harness_id, &req.scope_id)
            .map_err(|e| invalid(e.to_string()))?;
        let current_env = store::env(&tx, &req.harness_id)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(|| hidden())?;
        if page.scope_key != scope_key(&scope) || page.generation != current_env.generation {
            let err = stale("迟到或错代次的目录响应已丢弃，当前目录保持不变。");
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        }
        if let Some(current) = &current {
            if page.revision < current.revision {
                let err = stale("目录响应修订低于已接纳版本，已丢弃。");
                dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Err(err);
            }
            if page.revision == current.revision {
                let outcome = RefreshOutcome {
                    capabilities: caps_to_public(current),
                    replayed: true,
                    missing: current.missing.clone(),
                };
                dedup_finish(
                    &tx,
                    &req.request_id,
                    &dedup_ok(serde_json::to_value(&outcome).map_err(|e| invalid(e.to_string()))?),
                )?;
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Ok(outcome);
            }
        }
        // A page without a parseable deadline can never back a decision;
        // drop it with zero side effects, leaving the current catalog.
        let Some(expires_at_ms) = parse_rfc3339_millis(&page.expires_at) else {
            let err = invalid("目录响应有效期不是合法 RFC3339 时间戳，已丢弃。");
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        };
        // 补页另验，范围内合并: a supplementary page extends the same
        // scope's not-yet-complete catalog; a page arriving over a complete
        // catalog starts a new series and replaces it wholesale, so
        // withdrawn capabilities never survive a full refresh and pages
        // from older revisions or other scopes never mix in.
        let (model_ids, actions) = match &current {
            Some(current) if !current.complete => (
                merge_unique(&current.model_ids, &page.model_ids),
                merge_unique(&current.actions, &page.actions),
            ),
            _ => (page.model_ids.clone(), page.actions.clone()),
        };
        let row = store::CapsRow {
            id: store::next_id(&tx, "caps", "hcaps").map_err(|e| invalid(e.to_string()))?,
            harness_id: req.harness_id.clone(),
            scope_id: req.scope_id.clone(),
            revision: page.revision,
            selection: req.selection,
            generation: current_env.generation,
            observed_at: page.observed_at.clone(),
            expires_at: page.expires_at.clone(),
            expires_at_ms,
            complete: page.complete,
            missing: page.missing.clone(),
            model_ids,
            actions,
            evidence_id: page.evidence_id.clone(),
        };
        store::caps_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        let event = HarnessCapabilitiesChanged {
            event_id: store::next_id(&tx, "event", "hevent").map_err(|e| invalid(e.to_string()))?,
            harness_id: req.harness_id.clone(),
            scope_id: req.scope_id.clone(),
            revision: page.revision,
            reason: "refresh".to_string(),
        };
        store::event_insert(
            &tx,
            &store::EventRow {
                event_id: event.event_id.clone(),
                revision: page.revision,
                kind: "HarnessCapabilitiesChanged".to_string(),
                payload: serde_json::to_string(&event).map_err(|e| invalid(e.to_string()))?,
            },
        )
        .map_err(|e| invalid(e.to_string()))?;
        let outcome = RefreshOutcome {
            capabilities: caps_to_public(&row),
            replayed: false,
            missing: page.missing.clone(),
        };
        dedup_finish(
            &tx,
            &req.request_id,
            &dedup_ok(serde_json::to_value(&outcome).map_err(|e| invalid(e.to_string()))?),
        )?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(outcome)
    }

    /// InspectNativeSession (query/external_read): observe one bound
    /// session without waking or modifying it.
    pub fn harness_inspect_session(
        &mut self,
        port: &mut dyn HarnessPort,
        now: &str,
        req: &InspectNativeSession,
    ) -> Result<InspectionView, ApiError> {
        let now_ms = parse_now(now)?;
        let (session, env, scope, key) = match self.inspect_gate(
            now_ms,
            &req.request_id,
            &req.session_id,
            &req.scope_id,
            "InspectNativeSession",
            fingerprint(req)?,
        )? {
            Gate::Replay(outcome) => {
                return replay_as(&outcome, |mut view: InspectionView| {
                    view.replayed = true;
                    view
                });
            }
            Gate::Proceed(parts) => parts,
        };
        let _ = &scope;
        let observation = port.inspect(&InspectRequest {
            key: key.clone(),
            generation: env.generation,
        });
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let Some(observation) = observation else {
            let err = offline();
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        };
        if observation.native_thread != key.native_thread {
            // 身份不符隔离，不以恢复线程探测，不揭示细节。
            let err = hidden();
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        }
        let view = InspectionView {
            session: session_to_public(&session),
            reachable: observation.reachable,
            history: observation.history.clone(),
            verified_at: observation.verified_at.clone(),
            replayed: false,
        };
        dedup_finish(
            &tx,
            &req.request_id,
            &dedup_ok(serde_json::to_value(&view).map_err(|e| invalid(e.to_string()))?),
        )?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(view)
    }

    /// SubscribeNativeSession (query/external_read). The effective
    /// deadline is the earliest of the requested until, the read grant and
    /// the capability expiry. Replays neither re-subscribe nor extend.
    pub fn harness_subscribe_session(
        &mut self,
        port: &mut dyn HarnessPort,
        now: &str,
        req: &SubscribeNativeSession,
    ) -> Result<SubscriptionView, ApiError> {
        let now_ms = parse_now(now)?;
        // A malformed deadline is a malformed request: refuse before any
        // dedup record or port call exists.
        let until_ms = parse_rfc3339_millis(&req.until)
            .ok_or_else(|| invalid("订阅截止时间必须是合法 RFC3339 时间戳。"))?;
        let (session, env, scope, key) = match self.inspect_gate(
            now_ms,
            &req.request_id,
            &req.session_id,
            &req.scope_id,
            "SubscribeNativeSession",
            fingerprint(req)?,
        )? {
            Gate::Replay(outcome) => {
                return replay_as(&outcome, |mut view: SubscriptionView| {
                    view.replayed = true;
                    view
                });
            }
            Gate::Proceed(parts) => parts,
        };
        let grant_expiry = store::grant_min_expiry(
            &self.db,
            &env.source_id,
            &env.account_id,
            &env.profile_id,
            now_ms,
        )
        .map_err(|e| invalid(e.to_string()))?
        .ok_or_else(hidden)?;
        let caps = store::caps_current(&self.db, &env.id, &scope.id)
            .map_err(|e| invalid(e.to_string()))?
            .filter(|c| c.generation == env.generation)
            .ok_or_else(|| unsupported("能力目录未知，不能订阅。"))?;
        // The effective deadline is the earliest instant; its display text
        // travels with the integer so views stay readable.
        let (effective, effective_ms) = [
            (req.until.as_str(), until_ms),
            (grant_expiry.0.as_str(), grant_expiry.1),
            (caps.expires_at.as_str(), caps.expires_at_ms),
        ]
        .into_iter()
        .min_by_key(|(_, ms)| *ms)
        .map(|(text, ms)| (text.to_string(), ms))
        .unwrap_or_default();
        if passed(now_ms, effective_ms) {
            return Err(expired("读权或能力依据已过有效期，不能订阅。"));
        }
        let handle = port.subscribe(&SubscribeRequest {
            key: key.clone(),
            until: effective.clone(),
            generation: env.generation,
        });
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let Some(handle) = handle else {
            let err = offline();
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        };
        let row = store::SubscriptionRow {
            id: store::next_id(&tx, "subscription", "hsub").map_err(|e| invalid(e.to_string()))?,
            request_id: req.request_id.clone(),
            session_id: session.id.clone(),
            scope_id: scope.id.clone(),
            until: effective.clone(),
            until_ms: effective_ms,
            generation: env.generation,
            handle: Some(handle),
            state: "active".to_string(),
        };
        store::subscription_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        let view = SubscriptionView {
            subscription_id: row.id.clone(),
            session_id: session.id.clone(),
            until: effective,
            replayed: false,
        };
        dedup_finish(
            &tx,
            &req.request_id,
            &dedup_ok(serde_json::to_value(&view).map_err(|e| invalid(e.to_string()))?),
        )?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(view)
    }

    /// Cancel a subscription: local delivery stops immediately and the
    /// observation resource is released exactly once.
    pub fn harness_cancel_subscription(
        &mut self,
        port: &mut dyn HarnessPort,
        subscription_id: &str,
    ) -> Result<bool, ApiError> {
        let handle = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| invalid(e.to_string()))?;
            store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
            let Some(row) =
                store::subscription(&tx, subscription_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(ambiguous("未知订阅句柄。"));
            };
            let handle = if row.state == "active" {
                store::subscription_set_state_clear_handle(&tx, &row.id, "cancelled")
                    .map_err(|e| invalid(e.to_string()))?;
                row.handle.clone()
            } else {
                None
            };
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            handle
        };
        if let Some(handle) = &handle {
            port.unsubscribe(handle);
        }
        Ok(handle.is_some())
    }

    /// Revalidate a subscription before each delivery: identity,
    /// generation, read grant and deadline. Any failure stops the
    /// subscription without auto-resubscribing. Old-generation or closed
    /// handles report their terminal state.
    pub fn harness_poll_subscription(
        &mut self,
        port: &mut dyn HarnessPort,
        subscription_id: &str,
        now: &str,
    ) -> Result<String, ApiError> {
        let now_ms = parse_now(now)?;
        let release = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| invalid(e.to_string()))?;
            store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
            let Some(row) =
                store::subscription(&tx, subscription_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(ambiguous("未知订阅句柄。"));
            };
            if row.state != "active" {
                return Ok(row.state.clone());
            }
            let session = store::session(&tx, &row.session_id)
                .map_err(|e| invalid(e.to_string()))?
                .ok_or_else(|| invalid("Session 丢失。"))?;
            let env = store::env(&tx, &session.harness_id)
                .map_err(|e| invalid(e.to_string()))?
                .ok_or_else(hidden)?;
            let live = session.state == SESSION_BOUND
                && row.generation == env.generation
                && !passed(now_ms, row.until_ms)
                && store::grant_for(
                    &tx,
                    &env.source_id,
                    &env.account_id,
                    &env.profile_id,
                    now_ms,
                )
                .map_err(|e| invalid(e.to_string()))?
                .is_some();
            let release = if live {
                None
            } else {
                store::subscription_set_state_clear_handle(&tx, &row.id, "stopped")
                    .map_err(|e| invalid(e.to_string()))?;
                row.handle.clone()
            };
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            release
        };
        if let Some(handle) = &release {
            port.unsubscribe(handle);
            return Ok("stopped".to_string());
        }
        Ok("active".to_string())
    }

    /// Emit expiry events for accepted catalogs whose deadline passed and
    /// stop subscriptions past their deadline. Returns the number of
    /// events recorded. With a port, the expired subscriptions' external
    /// handles are released exactly once after the stop commits — the same
    /// symmetry cancel, poll and generation advance already have; handles
    /// left pending by an earlier port-less sweep are released on this
    /// pass at most once. Without a port the stop is local only and the
    /// pending handle stays recorded for a later port-equipped sweep.
    pub fn harness_sweep(
        &mut self,
        now: &str,
        port: Option<&mut dyn HarnessPort>,
    ) -> Result<usize, ApiError> {
        let now_ms = parse_now(now)?;
        let has_port = port.is_some();
        let mut released: Vec<String> = Vec::new();
        let count = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| invalid(e.to_string()))?;
            store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
            let mut count = 0;
            let mut stmt = tx
                .prepare("SELECT id FROM harness_env")
                .map_err(|e| invalid(e.to_string()))?;
            let env_ids: Vec<String> = stmt
                .query_map([], |row| row.get(0))
                .map_err(|e| invalid(e.to_string()))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| invalid(e.to_string()))?;
            drop(stmt);
            for env_id in env_ids {
                let Some(caps) =
                    store::caps_latest(&tx, &env_id).map_err(|e| invalid(e.to_string()))?
                else {
                    continue;
                };
                if !passed(now_ms, caps.expires_at_ms) {
                    continue;
                }
                let payload = HarnessCapabilitiesChanged {
                    event_id: store::next_id(&tx, "event", "hevent")
                        .map_err(|e| invalid(e.to_string()))?,
                    harness_id: env_id.clone(),
                    scope_id: caps.scope_id.clone(),
                    revision: caps.revision,
                    reason: "expired".to_string(),
                };
                let json = serde_json::to_string(&payload).map_err(|e| invalid(e.to_string()))?;
                // Dedup on the stable fields (harness, scope, revision, reason);
                // the eventId differs per emission and must not take part.
                let mut stmt = tx
                    .prepare(
                        "SELECT payload FROM harness_event WHERE kind='HarnessCapabilitiesChanged'",
                    )
                    .map_err(|e| invalid(e.to_string()))?;
                let payloads: Vec<String> = stmt
                    .query_map([], |row| row.get(0))
                    .map_err(|e| invalid(e.to_string()))?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(|e| invalid(e.to_string()))?;
                drop(stmt);
                let already = payloads.iter().any(|old| {
                    serde_json::from_str::<HarnessCapabilitiesChanged>(old)
                        .map(|e| {
                            e.harness_id == payload.harness_id
                                && e.scope_id == payload.scope_id
                                && e.revision == payload.revision
                                && e.reason == payload.reason
                        })
                        .unwrap_or(false)
                });
                if already {
                    continue;
                }
                store::event_insert(
                    &tx,
                    &store::EventRow {
                        event_id: payload.event_id.clone(),
                        revision: caps.revision,
                        kind: "HarnessCapabilitiesChanged".to_string(),
                        payload: json,
                    },
                )
                .map_err(|e| invalid(e.to_string()))?;
                count += 1;
            }
            let mut stmt = tx
                .prepare(
                    "SELECT id,handle FROM harness_subscription WHERE state='active' AND until_ms<=?1",
                )
                .map_err(|e| invalid(e.to_string()))?;
            let expired_subs: Vec<(String, Option<String>)> = stmt
                .query_map([now_ms], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(|e| invalid(e.to_string()))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| invalid(e.to_string()))?;
            drop(stmt);
            for (id, handle) in expired_subs {
                if has_port {
                    if let Some(handle) = handle {
                        released.push(handle);
                    }
                    store::subscription_set_state_clear_handle(&tx, &id, "stopped")
                        .map_err(|e| invalid(e.to_string()))?;
                } else {
                    store::subscription_set_state(&tx, &id, "stopped")
                        .map_err(|e| invalid(e.to_string()))?;
                }
            }
            if has_port {
                for (id, handle) in
                    store::stopped_subscription_handles(&tx).map_err(|e| invalid(e.to_string()))?
                {
                    store::subscription_set_state_clear_handle(&tx, &id, "stopped")
                        .map_err(|e| invalid(e.to_string()))?;
                    released.push(handle);
                }
            }
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            count
        };
        if let Some(port) = port {
            for handle in released {
                port.unsubscribe(&handle);
            }
        }
        Ok(count)
    }

    /// Recorded domain events in emission order (14 consumes by eventId
    /// dedup; no timestamps exist in this domain's design envelope).
    pub fn harness_events(&self) -> Result<Vec<HarnessEvent>, ApiError> {
        store::ensure(&self.db).map_err(|e| invalid(e.to_string()))?;
        let mut out = Vec::new();
        for row in store::events(&self.db).map_err(|e| invalid(e.to_string()))? {
            let event = match row.kind.as_str() {
                "HarnessCapabilitiesChanged" => HarnessEvent::CapabilitiesChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "SessionBound" => HarnessEvent::SessionBound(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "SessionAvailabilityChanged" => HarnessEvent::AvailabilityChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                other => return Err(invalid(format!("未知事件类别 {other}。"))),
            };
            out.push(event);
        }
        Ok(out)
    }
}

/// Union two capability lists, keeping the established order and dropping
/// duplicates (design: 数组去重).
fn merge_unique(base: &[String], extra: &[String]) -> Vec<String> {
    let mut merged = base.to_vec();
    for item in extra {
        if !merged.contains(item) {
            merged.push(item.clone());
        }
    }
    merged
}

/// Actions the human allowed, the environment supports and the host can
/// constrain — the intersection is observable in the preview result.
fn allowed_actions(actions: &[String], facts: &ScopeFacts) -> Vec<String> {
    actions
        .iter()
        .filter(|action| match action.as_str() {
            "inspect" => facts.inspect_side_effect_free,
            "subscribe" => facts.subscribe_side_effect_free,
            MODE_NEW => facts.can_create_independent,
            MODE_FORK => facts.source_read_ok && facts.fork_independent_ok,
            _ => true,
        })
        .cloned()
        .collect()
}

/// Read-only dedup check for external_read operations, run before the
/// remaining gates so a reused requestId with different parameters is
/// a conflict regardless of later staleness.
fn dedup_lookup(
    tx: &rusqlite::Connection,
    request_id: &str,
    action: &str,
    params: &str,
) -> Result<Option<Dedup>, ApiError> {
    if request_id.trim().is_empty() {
        return Err(invalid("requestId 必须非空。"));
    }
    match store::read_log(tx, request_id).map_err(|e| invalid(e.to_string()))? {
        Some(row) if row.action != action || row.params != params => Err(ApiError::new(
            code::REQUEST_MISMATCH,
            "同一请求标识提交了不同内容。",
            None,
            &["沿用原标识与原内容", "换新标识另获批准"],
        )),
        Some(row) if row.outcome == "pending" => Ok(Some(Dedup::Pending)),
        Some(row) => Ok(Some(Dedup::Replay(row.outcome))),
        None => Ok(None),
    }
}

/// Register the pending dedup record. This must be the last gate step
/// before the caller commits and only then calls the port, so no
/// external call happens before its read-only record exists.
fn dedup_register(
    tx: &rusqlite::Connection,
    request_id: &str,
    action: &str,
    params: &str,
) -> Result<(), ApiError> {
    store::read_log_insert(
        tx,
        &store::ReadLogRow {
            request_id: request_id.to_string(),
            action: action.to_string(),
            params: params.to_string(),
            outcome: "pending".to_string(),
        },
    )
    .map_err(|e| invalid(e.to_string()))
}

fn dedup_finish(
    tx: &rusqlite::Connection,
    request_id: &str,
    outcome: &str,
) -> Result<(), ApiError> {
    store::read_log_finish(tx, request_id, outcome).map_err(|e| invalid(e.to_string()))
}

enum Dedup {
    Replay(String),
    Pending,
}

enum Gate {
    Replay(String),
    Proceed((store::SessionRow, store::EnvRow, store::ScopeRow, NativeKey)),
}

fn dedup_ok(value: serde_json::Value) -> String {
    serde_json::json!({"ok": value}).to_string()
}

fn dedup_err(err: &ApiError) -> String {
    serde_json::json!({"err": err.code, "reason": err.reason}).to_string()
}

impl<P, W> crate::Core<P, W> {
    fn replay_refresh(&self, outcome: &str) -> Result<RefreshOutcome, ApiError> {
        replay_as(outcome, |mut value: RefreshOutcome| {
            value.replayed = true;
            value
        })
    }

    /// Shared gate for InspectNativeSession and SubscribeNativeSession:
    /// session, grant, dedup, scope currency, capability and the
    /// side-effect-free proof. The pending dedup record is committed
    /// before the caller's port call.
    fn inspect_gate(
        &mut self,
        now_ms: i64,
        request_id: &str,
        session_id: &str,
        scope_id: &str,
        action: &str,
        params: String,
    ) -> Result<Gate, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(session) = store::session(&tx, session_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        let Some(env) = store::env(&tx, &session.harness_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        require_grant(&tx, &env, now_ms)?;
        match dedup_lookup(&tx, request_id, action, &params)? {
            Some(Dedup::Replay(outcome)) => {
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Ok(Gate::Replay(outcome));
            }
            Some(Dedup::Pending) => {
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Err(outcome_uncertain());
            }
            None => {}
        }
        let Some(scope) = store::scope(&tx, scope_id).map_err(|e| invalid(e.to_string()))? else {
            return Err(stale("范围快照不存在或已失效。"));
        };
        if scope.generation != env.generation || scope.harness_id != env.id {
            // 身份不符或旧代次一律隔离，不以恢复线程探测。
            return Err(hidden());
        }
        if session.state == SESSION_CONFLICT {
            return Err(session_unavailable("归属证据冲突，隔离待核实。"));
        }
        let Some(key_str) = session.native_key.clone() else {
            return Err(hidden());
        };
        let key = NativeKey {
            source_id: env.source_id.clone(),
            account_id: env.account_id.clone(),
            profile_id: env.profile_id.clone(),
            native_thread: serde_json::from_str::<Vec<String>>(&key_str)
                .map(|v| v.get(3).cloned().unwrap_or_default())
                .unwrap_or_default(),
        };
        let caps = store::caps_current(&tx, &env.id, scope_id)
            .map_err(|e| invalid(e.to_string()))?
            .filter(|c| c.generation == env.generation)
            .ok_or_else(|| unsupported("能力目录未知，不能读取原生上下文。"))?;
        if passed(now_ms, caps.expires_at_ms) {
            return Err(expired("能力目录已过期，不能读取原生上下文。"));
        }
        let needed = if action == "InspectNativeSession" {
            "inspect"
        } else {
            "subscribe"
        };
        if !caps.complete || !caps.actions.iter().any(|a| a == needed) {
            return Err(unsupported(format!("当前能力目录不支持 {needed}。")));
        }
        let facts: ScopeFacts =
            serde_json::from_str(&scope.facts).map_err(|e| invalid(e.to_string()))?;
        let side_effect_free = if action == "InspectNativeSession" {
            facts.inspect_side_effect_free
        } else {
            facts.subscribe_side_effect_free
        };
        if !side_effect_free {
            return Err(unsupported(
                "无法证明读取无副作用，或订阅会唤醒、恢复、修改线程，拒绝探测。",
            ));
        }
        dedup_register(&tx, request_id, action, &params)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(Gate::Proceed((session, env, scope, key)))
    }
}

fn replay_as<T, F>(outcome: &str, finish: F) -> Result<T, ApiError>
where
    T: serde::de::DeserializeOwned,
    F: FnOnce(T) -> T,
{
    let value: serde_json::Value =
        serde_json::from_str(outcome).map_err(|e| invalid(format!("读取登记损坏：{e}")))?;
    if let Some(err) = value.get("err") {
        return Err(ApiError::new(
            err.as_str().unwrap_or(code::SENDER),
            value
                .get("reason")
                .and_then(|r| r.as_str())
                .unwrap_or("登记的失败结果。"),
            None,
            &["沿用原标识与原内容", "换新标识另获批准"],
        ));
    }
    let ok = value
        .get("ok")
        .cloned()
        .ok_or_else(|| invalid("读取登记损坏。"))?;
    let parsed: T = serde_json::from_value(ok).map_err(|e| invalid(e.to_string()))?;
    Ok(finish(parsed))
}
