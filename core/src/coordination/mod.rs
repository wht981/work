//! Domain coordination (modules 03, 13; issue #71): verified users, teams,
//! participation (single writer for Project membership), long-lived Bots,
//! immutable BotConfig versions, scoped BotMemory, Director seats,
//! CoordinationProposal / CoordinationStep / DirectorInvitation, and the
//! coordination-side seams for original-attempt linking, tool-return and
//! follow-up proposals.
//!
//! Public wire objects, action inputs and events reuse `handoff::api` (ADR
//! 0009); this module defines no second public contract type and never edits
//! `contracts/`. Errors are `handoff::api::ApiError` with canonical snake_case
//! codes from ADR 0009 `errorMapping`. Local write/return/execution effects and
//! sibling-domain facts enter only through the narrow ports in `port.rs`.

mod domain;
mod port;
mod store;
#[cfg(test)]
mod tests;
mod time;

use handoff::api::code;
use handoff::api::coordination::{
    Bot, BotConfig, BotMemory, CoordinationChanged, CoordinationProposal, CoordinationStep,
    Director, DirectorChanged, DirectorInvitation, InvitationChanged, ParticipantChanged,
    Participation, Team,
};
use handoff::api::execution::{ReconcileToolReturn, ReturnToolResult, ToolReturn};
use handoff::api::ApiError;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

pub use port::{
    BotConfigDraft, ContainerFact, CoordinationFactsPort, ExecutionCoordinationPort, InputRefFact,
    LimitFact, MemoryDraft, NoExecutionBridge, ProposalDraft, ReturnReconcileOutcome, SourceAccess,
    StepDeliveryFact, StepDraft, TargetRefFact,
};

pub const BOT_ENABLED: &str = "enabled";
pub const BOT_DISABLED: &str = "disabled";
pub const BOT_DELETED: &str = "deleted";

pub const PROP_OPEN: &str = "open";
pub const PROP_SELECTED: &str = "selected";
pub const PROP_WITHDRAWN: &str = "withdrawn";
pub const PROP_STALE: &str = "stale";

pub const KIND_USER: &str = "User";
pub const KIND_BOT: &str = "Bot";

/// Core clock / trusted session context supplied by the host on every call.
/// Permissions are the caller's current effective permissions; withdrawn
/// permissions must be removed by the host before calling.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActorContext {
    pub user_id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    /// `user`, `bot`, `tool` or `flow`. Human-only actions require `user`.
    pub actor_kind: String,
    pub permissions: Vec<String>,
    pub verified: bool,
}

impl ActorContext {
    pub fn user(user_id: &str) -> Self {
        Self {
            user_id: user_id.to_string(),
            source_id: "local".to_string(),
            account_id: "acct-local".to_string(),
            profile_id: "prof-local".to_string(),
            actor_kind: "user".to_string(),
            permissions: vec!["read".to_string(), "write".to_string()],
            verified: true,
        }
    }

    pub fn has(&self, permission: &str) -> bool {
        self.permissions.iter().any(|p| p == permission)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BotSaveResult {
    pub bot: Bot,
    pub config: BotConfig,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChangeBotStateResult {
    pub bot: Bot,
    pub unhandled_tasks: Vec<String>,
    pub inflight_runs: Vec<String>,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaveTeamResult {
    pub team: Team,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetParticipationResult {
    pub participation: Participation,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChangeBotMemoryResult {
    pub memory: BotMemory,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetDirectorResult {
    pub director: Director,
    pub affected_proposals: Vec<String>,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProposeCoordinationResult {
    pub proposal: CoordinationProposal,
    pub steps: Vec<CoordinationStep>,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelectCoordinationResult {
    pub proposal: CoordinationProposal,
    pub dispatched: bool,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetInvitationResult {
    pub invitation: DirectorInvitation,
    pub should_notify_now: bool,
    pub notice_reason: String,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotImpactView {
    pub impact_ref: String,
    pub bot_id: String,
    pub bot_revision: i64,
    pub state: String,
    pub director_scopes: Vec<String>,
    pub automations: Vec<String>,
    pub unhandled_tasks: Vec<String>,
    pub inflight_runs: Vec<String>,
    pub memory_ids: Vec<String>,
    pub open_proposals: Vec<String>,
    pub can_delete: bool,
    pub expires_at: String,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerImpactView {
    pub impact_ref: String,
    pub container_kind: String,
    pub container_id: String,
    pub active_participations: Vec<String>,
    pub expires_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImpactView {
    Bot(BotImpactView),
    Container(ContainerImpactView),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitationNotice {
    pub proposal_id: String,
    pub invitation_revision: i64,
    pub proposal_revision: i64,
    pub should_notify: bool,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReadCoordinationResult {
    pub view: String,
    pub scope_ref: String,
    pub as_of: String,
    pub snapshot_seq: i64,
    pub users: Vec<handoff::api::coordination::User>,
    pub teams: Vec<Team>,
    pub participations: Vec<Participation>,
    pub bots: Vec<Bot>,
    pub configs: Vec<BotConfig>,
    pub memories: Vec<BotMemory>,
    pub directors: Vec<Director>,
    pub proposals: Vec<CoordinationProposal>,
    pub steps: Vec<CoordinationStep>,
    pub invitations: Vec<DirectorInvitation>,
    pub impact: Option<ImpactView>,
    pub notices: Vec<InvitationNotice>,
    pub sources: Vec<String>,
    pub gaps: Vec<String>,
    pub allowed: Vec<String>,
    pub next_page_ref: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepRunLinkView {
    pub proposal_id: String,
    pub step_id: String,
    pub child_run_id: String,
    pub parent_run_id: Option<String>,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepReturnView {
    pub proposal_id: String,
    pub step_id: String,
    pub tool_return: ToolReturn,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReconcileReturnView {
    pub tool_return: ToolReturn,
    pub queried: bool,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowupAssessment {
    pub allowed: bool,
    pub already_started: bool,
    pub unknown_blocked: bool,
    pub takeover_allowed: bool,
    pub needs_new_run: bool,
    pub parent_run_id: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CoordinationEvent {
    ParticipantChanged(ParticipantChanged),
    DirectorChanged(DirectorChanged),
    CoordinationChanged(CoordinationChanged),
    InvitationChanged(InvitationChanged),
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredCoordinationEvent {
    pub seq: i64,
    pub event: CoordinationEvent,
}

pub type CoordResult<T> = Result<T, ApiError>;

pub(crate) fn sender_err() -> ApiError {
    ApiError::new(
        code::SENDER,
        "调用方身份或宿主会话未核实。",
        None,
        &["核实宿主身份后重试"],
    )
}

pub(crate) fn hidden() -> ApiError {
    ApiError::new(
        code::NOT_PERMITTED,
        "无权或对象不可见，不揭示对象是否存在。",
        None,
        &["申请授权", "仅保留可核实读取"],
    )
}

pub(crate) fn not_permitted(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::NOT_PERMITTED,
        reason,
        None,
        &["申请授权", "仅保留可核实读取"],
    )
}

pub(crate) fn invalid(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::INVALID,
        reason,
        None,
        &["按描述符修正报文", "重读本地状态"],
    )
}

pub(crate) fn stale(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::REVISION_MISMATCH,
        reason,
        None,
        &["重读当前状态", "基于新修订重试"],
    )
}

pub(crate) fn conflict(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::REQUEST_MISMATCH,
        reason,
        None,
        &["沿用原标识与原内容", "换新标识重新提交"],
    )
}

pub(crate) fn clarify(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::TARGET_MISMATCH,
        reason,
        None,
        &["明确目标或补齐版本", "重新预览后提交"],
    )
}

pub(crate) fn expired(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::AUTHORIZATION_EXPIRED,
        reason,
        None,
        &["重新核实并另获批准", "不恢复旧批准"],
    )
}

pub(crate) fn withdrawn(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::AUTHORIZATION_WITHDRAWN,
        reason,
        None,
        &["停止相关读写", "仅保留合法失效出处"],
    )
}

pub(crate) fn busy(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::WRITE_LOCK_HELD,
        reason,
        None,
        &["先处理未结事项", "重读影响预览"],
    )
}

pub(crate) fn uncertain(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::OUTCOME_UNCERTAIN,
        reason,
        None,
        &["核对原尝试", "禁止自动重发或接管"],
    )
}

pub(crate) fn target_missing(reason: impl Into<String>) -> ApiError {
    ApiError::new(code::TARGET_MISSING, reason, None, &["明确目标引用后重试"])
}

pub(crate) fn db_err(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(
        code::TEMPORARILY_UNAVAILABLE,
        format!("本地持久化失败，整笔回滚：{e}"),
        None,
        &["重读本地状态", "稍后重试"],
    )
}

/// Owned frozen plan for linking a step to a #70 Run. Carries no borrow of
/// `Connection`, so the caller can drop precheck borrows, run `apply_bridge`
/// on `&mut Core` in safe Rust, then pass the plan to `link_step_run_commit`.
#[derive(Clone, Debug)]
pub struct LinkStepRunPlan {
    proposal_id: String,
    step_id: String,
    child_run_id: String,
    parent_run_id: Option<String>,
    already_linked: bool,
    principal_key: String,
}

impl LinkStepRunPlan {
    pub fn proposal_id(&self) -> &str {
        &self.proposal_id
    }
    pub fn step_id(&self) -> &str {
        &self.step_id
    }
    pub fn child_run_id(&self) -> &str {
        &self.child_run_id
    }
    pub fn parent_run_id(&self) -> Option<&str> {
        self.parent_run_id.as_deref()
    }
}

#[derive(Clone, Debug)]
pub struct ReturnOriginReady {
    step_id: String,
    proposal_id: String,
    params: String,
    req: ReturnToolResult,
    principal_key: String,
}

impl ReturnOriginReady {
    pub fn request_id(&self) -> &str {
        &self.req.request_id
    }
    pub fn proposal_id(&self) -> &str {
        &self.proposal_id
    }
    pub fn step_id(&self) -> &str {
        &self.step_id
    }
}

#[derive(Clone, Debug)]
pub enum ReturnOriginPlan {
    Replay(StepReturnView),
    Ready(ReturnOriginReady),
}

#[derive(Clone, Debug)]
pub struct ReconcileReturnQueryPlan {
    run_id: String,
    call_id: String,
    params: String,
    req: ReconcileToolReturn,
    principal_key: String,
}

impl ReconcileReturnQueryPlan {
    pub fn request_id(&self) -> &str {
        &self.req.request_id
    }
    pub fn return_id(&self) -> &str {
        &self.req.return_id
    }
}

#[derive(Clone, Debug)]
pub enum ReconcileReturnPlan {
    Replay(ReconcileReturnView),
    Query(ReconcileReturnQueryPlan),
}

pub fn init(db: &Connection) -> anyhow::Result<()> {
    store::apply(db)
}

/// Coordination domain service. Deliberately holds NO `&Connection` so a
/// bridge borrowing `&mut Core` never overlaps a connection reference held by
/// this struct (pure safe Rust, no E0502). Methods borrow `db` only for short
/// local phases; bridge calls run between precheck and commit on owned plans.
pub struct CoordinationDomain<'f> {
    pub(crate) facts: &'f dyn CoordinationFactsPort,
    pub(crate) page_size: usize,
    pub(crate) page_ttl_ms: i64,
    pub(crate) impact_ttl_ms: i64,
}

impl<'f> CoordinationDomain<'f> {
    pub fn new(facts: &'f dyn CoordinationFactsPort) -> Self {
        Self {
            facts,
            page_size: 50,
            page_ttl_ms: 60_000,
            impact_ttl_ms: 300_000,
        }
    }

    pub fn set_page_size(&mut self, size: usize) {
        self.page_size = size.max(1);
    }

    pub fn set_page_ttl_ms(&mut self, ttl_ms: i64) {
        self.page_ttl_ms = ttl_ms.max(1);
    }

    pub fn set_impact_ttl_ms(&mut self, ttl_ms: i64) {
        self.impact_ttl_ms = ttl_ms.max(1);
    }

    /// Events persisted in the caller's transaction; exact four contract
    /// kinds and exact field sets (no body, reason or memory content).
    pub fn events(&self, db: &Connection) -> CoordResult<Vec<StoredCoordinationEvent>> {
        init(db).map_err(db_err)?;
        let rows = store::event_rows(db).map_err(db_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for (seq, kind, payload) in rows {
            let event = match kind.as_str() {
                "ParticipantChanged" => CoordinationEvent::ParticipantChanged(
                    serde_json::from_str(&payload).map_err(db_err)?,
                ),
                "DirectorChanged" => CoordinationEvent::DirectorChanged(
                    serde_json::from_str(&payload).map_err(db_err)?,
                ),
                "CoordinationChanged" => CoordinationEvent::CoordinationChanged(
                    serde_json::from_str(&payload).map_err(db_err)?,
                ),
                "InvitationChanged" => CoordinationEvent::InvitationChanged(
                    serde_json::from_str(&payload).map_err(db_err)?,
                ),
                other => return Err(invalid(format!("未知协调事件类别 {other}"))),
            };
            out.push(StoredCoordinationEvent { seq, event });
        }
        Ok(out)
    }

    pub fn cached_memory_count(&self, db: &Connection, bot_id: Option<&str>) -> CoordResult<i64> {
        store::cache_count(db, bot_id).map_err(db_err)
    }
}
