//! Execution domain (modules 09, 10; issue #70): execution scopes, single-use
//! grants, single-writer runs, receipts, run approvals, targeted stops and
//! tool returns on the trusted core. Implements every action and event of
//! `design/api/domains/execution/contract.json`:
//!
//! ReadRun, ReadExecutionScope, RequestExecutionApproval, DecideExecutionGrant,
//! RevokeExecutionGrant, AnswerRunApproval, SubmitRun, ReconcileRun,
//! ReconcileToolReturn, StopRun, ReturnToolResult; and the events RunChanged,
//! ReceiptRecorded, ExecutionGrantChanged, RunApprovalChanged, RunStopChanged
//! and ToolReturnChanged.
//!
//! Public wire types come from `handoff::api::execution` (ADR 0009); this
//! module defines no second set of public contract types. Errors are
//! `handoff::api::ApiError` with canonical snake_case codes.
//!
//! The module is the single authority for whether a concrete action may be
//! sent, which logical writer is held, and how an attempt/receipt is recorded.
//! External effects and read-only reconciliation pass through the narrow
//! `ExecutionPort` / `ReconcilePort` traits in `port.rs`; nothing here starts a
//! process, reads a real account or calls a model. #74 wires these facts into
//! the numbered migrations and replaces the old #13 execution path (see
//! README for the exact seams).
mod port;
mod store;
#[cfg(test)]
mod tests;
mod time;

use handoff::api::code;
use handoff::api::execution::{
    AnswerRunApproval, DecideExecutionGrant, ExecutionGrant, ExecutionGrantChanged, ExecutionScope,
    ReadExecutionScope, ReadRun, Receipt, ReceiptRecorded, ReconcileRun, ReconcileToolReturn,
    RequestExecutionApproval, ReturnToolResult, RevokeExecutionGrant, Run, RunApproval,
    RunApprovalChanged, RunChanged, RunStop, RunStopChanged, StopRun, SubmitRun, ToolReturn,
    ToolReturnChanged,
};
use handoff::api::ApiError;
pub use port::{
    AcquireRequest, AnswerAck, ApprovalAnswerRequest, ExecutionPort, Lease, ReceiptObservation,
    ReconcilePort, ReconcileRequest, ReturnAck, ReturnProof, ReturnReconcileRequest, SendAck,
    SendRequest, StartAck, StartRequest, StopAck, StopRequest, ToolReturnRequest,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use time::parse_rfc3339_millis;

pub const DECISION_ALLOW: &str = "allow";
pub const DECISION_DENY: &str = "deny";

pub const RUN_UNKNOWN: &str = "unknown";
pub const RUN_NOT_SENT: &str = "not_sent";
pub const RUN_ACCEPTED: &str = "accepted";
pub const RUN_SUCCEEDED: &str = "succeeded";
pub const RUN_FAILED: &str = "failed";
pub const RUN_INTERRUPTED: &str = "interrupted";

pub const KIND_NOT_SENT: &str = "not_sent";
pub const KIND_ACCEPTED: &str = "accepted";
pub const KIND_PROGRESS: &str = "progress";
pub const KIND_SUCCEEDED: &str = "succeeded";
pub const KIND_FAILED: &str = "failed";
pub const KIND_INTERRUPTED: &str = "interrupted";

pub const APPROVAL_PENDING: &str = "pending";
pub const APPROVAL_UNKNOWN: &str = "unknown";
pub const APPROVAL_RESOLVED: &str = "resolved";
pub const APPROVAL_INVALID: &str = "invalid";

/// Trusted caller identity for every entry point. Permissions are the current
/// effective grants (withdrawn permission is removed before a replay); the
/// module never trusts page-reported identity.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DispatchCaller {
    pub source_id: String,
    pub actor_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub permissions: Vec<String>,
    /// A manager may inspect/revoke within the same profile but can never
    /// approve or execute on the actor's behalf.
    pub manager: bool,
}

impl DispatchCaller {
    pub fn new(
        source_id: impl Into<String>,
        actor_id: impl Into<String>,
        account_id: impl Into<String>,
        profile_id: impl Into<String>,
        permissions: &[&str],
    ) -> Self {
        Self {
            source_id: source_id.into(),
            actor_id: actor_id.into(),
            account_id: account_id.into(),
            profile_id: profile_id.into(),
            permissions: permissions.iter().map(|s| s.to_string()).collect(),
            manager: false,
        }
    }

    pub fn as_manager(mut self) -> Self {
        self.manager = true;
        self
    }

    pub fn has(&self, permission: &str) -> bool {
        self.permissions.iter().any(|p| p == permission)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopeView {
    pub scope: ExecutionScope,
    pub pending_approval: bool,
    pub approved: bool,
    pub grants: Vec<ExecutionGrant>,
    pub differences: Vec<String>,
    pub limitations: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalRequestView {
    pub request_id: String,
    pub scope_id: String,
    pub scope_revision: i64,
    pub state: String,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantDecisionView {
    pub scope_id: String,
    pub scope_revision: i64,
    pub decision: String,
    pub grant: Option<ExecutionGrant>,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantRevokeView {
    pub grant: ExecutionGrant,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitView {
    pub run: Run,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadRunView {
    pub runs: Vec<Run>,
    pub missing: Vec<String>,
    pub allowed: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReconcileView {
    pub run: Run,
    pub queried: bool,
    pub replayed: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolReturnReconcileView {
    pub tool_return: ToolReturn,
    pub queried: bool,
    pub replayed: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnswerView {
    pub approval: RunApproval,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StopView {
    pub stop: RunStop,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolReturnView {
    pub tool_return: ToolReturn,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReceiptOutcome {
    pub recorded: bool,
    pub run: Option<Run>,
    pub receipt: Option<Receipt>,
    pub reason: Option<String>,
}

/// Trusted adapter report that creates one pending native approval bound to
/// a concrete run, route and connection generation.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunApprovalObservation {
    pub run_id: String,
    pub route_id: String,
    pub generation: i64,
    pub item_id: String,
    pub native_approval_id: String,
    pub scope_id: String,
    pub expires_at: String,
}

/// Internal chat link metadata written atomically with grant spend and Run insert.
pub(crate) struct ChatRunLinkMeta<'a> {
    pub chat_request_id: &'a str,
    pub chat_id: &'a str,
    pub message_id: &'a str,
    pub harness_id: &'a str,
}

/// Trusted run provenance context. Each field binds once from NULL and can
/// never be rebound to a different value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunContext {
    pub chat_id: Option<String>,
    pub message_id: Option<String>,
    pub session_id: Option<String>,
    pub harness_id: Option<String>,
    pub bot_id: Option<String>,
    pub delivery_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExecutionEvent {
    RunChanged(RunChanged),
    ReceiptRecorded(ReceiptRecorded),
    ExecutionGrantChanged(ExecutionGrantChanged),
    RunApprovalChanged(RunApprovalChanged),
    RunStopChanged(RunStopChanged),
    ToolReturnChanged(ToolReturnChanged),
}

fn hidden() -> ApiError {
    ApiError::new(
        code::NOT_PERMITTED,
        "无权或对象不可见，不揭示旧记录是否存在。",
        None,
        &["申请授权", "仅保留可核实读取"],
    )
}

fn not_permitted(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::NOT_PERMITTED,
        reason,
        None,
        &["申请授权", "仅保留可核实读取"],
    )
}

fn invalid(reason: impl Into<String>) -> ApiError {
    ApiError::new(code::INVALID, reason, None, &["按描述符修正报文"])
}

fn stale(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::REVISION_MISMATCH,
        reason,
        None,
        &["重读当前状态", "基于新修订重试"],
    )
}

fn expired(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::AUTHORIZATION_EXPIRED,
        reason,
        None,
        &["重新核实并另获批准", "不恢复旧批准"],
    )
}

fn withdrawn(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::AUTHORIZATION_WITHDRAWN,
        reason,
        None,
        &["停止相关读写", "仅保留可合法显示的事实"],
    )
}

fn spent_err() -> ApiError {
    ApiError::new(
        code::AUTHORIZATION_SPENT,
        "单次许可已被原尝试核销，重试需要新批准。",
        None,
        &["新批准另建尝试", "查原尝试"],
    )
}

fn busy() -> ApiError {
    ApiError::new(
        code::WRITE_LOCK_HELD,
        "目标线程写权被占用。",
        None,
        &["等待或另选目标", "不重发"],
    )
}

fn request_mismatch() -> ApiError {
    ApiError::new(
        code::REQUEST_MISMATCH,
        "同一请求标识提交了不同内容或主体，不返回旧记录。",
        None,
        &["沿用原标识与原内容", "换新标识另获批准"],
    )
}

fn target_mismatch(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::TARGET_MISMATCH,
        reason,
        None,
        &["重读当前目标", "留在原处消歧"],
    )
}

fn uncertain(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::OUTCOME_UNCERTAIN,
        reason,
        None,
        &["人工核清原请求", "禁止自动重发"],
    )
}

fn unavailable(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::TEMPORARILY_UNAVAILABLE,
        reason,
        None,
        &["稍后重读", "保留现场"],
    )
}

fn db_err(e: impl std::fmt::Display) -> ApiError {
    unavailable(format!("持久化失败：{e}"))
}

fn require_perm(caller: &DispatchCaller, permission: &str) -> Result<(), ApiError> {
    if caller.has(permission) {
        Ok(())
    } else {
        Err(hidden())
    }
}

fn passed(now_ms: i64, deadline_ms: i64) -> bool {
    now_ms >= deadline_ms
}

fn parse_now(now: &str) -> Result<i64, ApiError> {
    parse_rfc3339_millis(now).ok_or_else(|| invalid("调用方时间必须是合法 RFC3339 时间戳。"))
}

fn visible_scope(caller: &DispatchCaller, scope: &store::ScopeRow) -> bool {
    caller.source_id == scope.source_id
        && caller.account_id == scope.account_id
        && caller.profile_id == scope.profile_id
        && (caller.manager || caller.actor_id == scope.actor_id)
}

fn visible_run(caller: &DispatchCaller, run: &store::RunRow) -> bool {
    caller.source_id == run.source_id
        && caller.account_id == run.account_id
        && caller.profile_id == run.profile_id
        && (caller.manager || caller.actor_id == run.actor_id)
}

fn is_terminal(state: &str) -> bool {
    matches!(state, RUN_SUCCEEDED | RUN_FAILED | RUN_INTERRUPTED)
}

fn valid_kind(kind: &str) -> bool {
    matches!(
        kind,
        KIND_NOT_SENT
            | KIND_ACCEPTED
            | KIND_PROGRESS
            | KIND_SUCCEEDED
            | KIND_FAILED
            | KIND_INTERRUPTED
    )
}

/// The single purpose a grant issued for one frozen scope carries. Contract
/// permissions map directly; any other action label is an external dispatch
/// purpose and therefore requires the independent `execute` permission.
fn scope_permission(action: &str) -> &str {
    match action {
        "disclose" => "disclose",
        "approve" => "approve",
        "read" => "read",
        "write" => "write",
        "external_read" => "external_read",
        _ => "execute",
    }
}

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
        serde_json::Value::Array(items) => items.iter().map(canonical).collect::<Vec<_>>().into(),
        other => other.clone(),
    }
}

fn fingerprint(value: &impl Serialize) -> Result<String, ApiError> {
    let value = serde_json::to_value(value).map_err(|e| invalid(e.to_string()))?;
    serde_json::to_string(&canonical(&value)).map_err(|e| invalid(e.to_string()))
}

fn ok_outcome(kind: &str, id: &str) -> String {
    serde_json::json!({"ok": {"kind": kind, "id": id}}).to_string()
}

fn replay_id(outcome: &str) -> Result<String, ApiError> {
    let value: serde_json::Value =
        serde_json::from_str(outcome).map_err(|e| invalid(format!("读取登记损坏：{e}")))?;
    value
        .get("ok")
        .and_then(|o| o.get("id"))
        .and_then(|id| id.as_str())
        .map(str::to_string)
        .ok_or_else(|| invalid("读取登记损坏。"))
}

enum Dedup {
    None,
    Pending,
    Replay(String),
}

/// requestId ledger comparison includes subject (source/actor/account/profile)
/// so a reused id across subjects is a conflict and never leaks old content.
fn check_request(
    tx: &Transaction<'_>,
    request_id: &str,
    action: &str,
    caller: &DispatchCaller,
    params: &str,
) -> Result<Dedup, ApiError> {
    if request_id.trim().is_empty() {
        return Err(invalid("requestId 必须非空。"));
    }
    let Some(row) = store::request(tx, request_id).map_err(db_err)? else {
        return Ok(Dedup::None);
    };
    if row.action != action
        || row.source_id != caller.source_id
        || row.actor_id != caller.actor_id
        || row.account_id != caller.account_id
        || row.profile_id != caller.profile_id
        || row.params != params
    {
        return Err(request_mismatch());
    }
    if row.outcome == "pending" {
        Ok(Dedup::Pending)
    } else {
        Ok(Dedup::Replay(row.outcome))
    }
}

fn insert_request(
    tx: &Transaction<'_>,
    request_id: &str,
    action: &str,
    caller: &DispatchCaller,
    params: &str,
    outcome: &str,
) -> Result<(), ApiError> {
    store::request_insert(
        tx,
        &store::RequestRow {
            request_id: request_id.to_string(),
            action: action.to_string(),
            source_id: caller.source_id.clone(),
            actor_id: caller.actor_id.clone(),
            account_id: caller.account_id.clone(),
            profile_id: caller.profile_id.clone(),
            params: params.to_string(),
            outcome: outcome.to_string(),
        },
    )
    .map_err(db_err)
}

fn scope_to_public(row: &store::ScopeRow) -> ExecutionScope {
    ExecutionScope {
        id: row.id.clone(),
        revision: row.revision,
        actor_id: row.actor_id.clone(),
        origin_id: row.origin_id.clone(),
        action: row.action.clone(),
        account_id: row.account_id.clone(),
        profile_id: row.profile_id.clone(),
        target_id: row.target_id.clone(),
        target_version: row.target_version.clone(),
        content_ref: row.content_ref.clone(),
        route_ref: row.route_ref.clone(),
        capability_revision: row.capability_revision,
        limits_ref: row.limits_ref.clone(),
        expires_at: row.expires_at.clone(),
    }
}

fn grant_to_public(row: &store::GrantRow) -> ExecutionGrant {
    ExecutionGrant {
        id: row.id.clone(),
        revision: row.revision,
        scope_id: row.scope_id.clone(),
        scope_revision: row.scope_revision,
        authority_id: row.authority_id.clone(),
        permission: row.permission.clone(),
        expires_at: row.expires_at.clone(),
        revoked: row.revoked,
        spent_by: row.spent_by.clone(),
    }
}

fn run_to_public(row: &store::RunRow) -> Run {
    Run {
        id: row.id.clone(),
        request_id: row.request_id.clone(),
        revision: row.revision,
        state: row.state.clone(),
        actor_id: row.actor_id.clone(),
        scope_id: row.scope_id.clone(),
        grant_id: row.grant_id.clone(),
        target_version: row.target_version.clone(),
        origin_id: row.origin_id.clone(),
        message_id: row.message_id.clone(),
        chat_id: row.chat_id.clone(),
        session_id: row.session_id.clone(),
        harness_id: row.harness_id.clone(),
        bot_id: row.bot_id.clone(),
        parent_run_id: row.parent_run_id.clone(),
        retry_of: row.retry_of.clone(),
        delivery_ids: row.delivery_ids.clone(),
        native_run_id: row.native_run_id.clone(),
        checked_at: row.checked_at.clone(),
    }
}

fn receipt_to_public(row: &store::ReceiptRow) -> Receipt {
    Receipt {
        id: row.id.clone(),
        run_id: row.run_id.clone(),
        source_id: row.source_id.clone(),
        event_id: row.event_id.clone(),
        target_version: row.target_version.clone(),
        kind: row.kind.clone(),
        evidence_id: row.evidence_id.clone(),
        observed_at: row.observed_at.clone(),
        run_revision: row.run_revision,
    }
}

fn approval_to_public(row: &store::ApprovalRow) -> RunApproval {
    RunApproval {
        id: row.id.clone(),
        run_id: row.run_id.clone(),
        revision: row.revision,
        route_id: row.route_id.clone(),
        item_id: row.item_id.clone(),
        native_approval_id: row.native_approval_id.clone(),
        scope_id: row.scope_id.clone(),
        expires_at: row.expires_at.clone(),
        state: row.state.clone(),
    }
}

fn stop_to_public(row: &store::StopRow) -> RunStop {
    RunStop {
        id: row.id.clone(),
        run_id: row.run_id.clone(),
        route_id: row.route_id.clone(),
        revision: row.revision,
        state: row.state.clone(),
        effects_ref: row.effects_ref.clone(),
    }
}

fn return_to_public(row: &store::ToolReturnRow) -> ToolReturn {
    ToolReturn {
        id: row.id.clone(),
        run_id: row.run_id.clone(),
        call_id: row.call_id.clone(),
        review_run_id: row.review_run_id.clone(),
        delivery_id: row.delivery_id.clone(),
        version: row.version.clone(),
        route_id: row.route_id.clone(),
        revision: row.revision,
        state: row.state.clone(),
    }
}

fn emit(tx: &Transaction<'_>, now: &str, event: &ExecutionEvent) -> Result<(), ApiError> {
    let event_id = store::next_id(tx, "event", "devent").map_err(db_err)?;
    let (kind, payload, revision) = match event {
        ExecutionEvent::RunChanged(e) => (
            "RunChanged",
            serde_json::to_string(&RunChanged {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
        ExecutionEvent::ReceiptRecorded(e) => (
            "ReceiptRecorded",
            serde_json::to_string(&ReceiptRecorded {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
        ExecutionEvent::ExecutionGrantChanged(e) => (
            "ExecutionGrantChanged",
            serde_json::to_string(&ExecutionGrantChanged {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
        ExecutionEvent::RunApprovalChanged(e) => (
            "RunApprovalChanged",
            serde_json::to_string(&RunApprovalChanged {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
        ExecutionEvent::RunStopChanged(e) => (
            "RunStopChanged",
            serde_json::to_string(&RunStopChanged {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
        ExecutionEvent::ToolReturnChanged(e) => (
            "ToolReturnChanged",
            serde_json::to_string(&ToolReturnChanged {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
    };
    let payload = payload.map_err(|e| invalid(e.to_string()))?;
    store::event_insert(
        tx,
        &store::EventRow {
            event_id,
            revision,
            kind: kind.to_string(),
            payload,
        },
    )
    .map_err(db_err)
}

fn emit_run_changed(
    tx: &Transaction<'_>,
    now: &str,
    run_id: &str,
    state: &str,
    receipt_id: Option<String>,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::RunChanged(RunChanged {
            event_id: String::new(),
            run_id: run_id.to_string(),
            state: state.to_string(),
            receipt_id,
            revision,
            occurred_at: String::new(),
        }),
    )
}

fn emit_receipt_recorded(
    tx: &Transaction<'_>,
    now: &str,
    run_id: &str,
    receipt_id: &str,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::ReceiptRecorded(ReceiptRecorded {
            event_id: String::new(),
            run_id: run_id.to_string(),
            receipt_id: receipt_id.to_string(),
            revision,
            occurred_at: String::new(),
        }),
    )
}

fn emit_grant_changed(
    tx: &Transaction<'_>,
    now: &str,
    grant_id: &str,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::ExecutionGrantChanged(ExecutionGrantChanged {
            event_id: String::new(),
            grant_id: grant_id.to_string(),
            revision,
            occurred_at: String::new(),
        }),
    )
}

fn emit_approval_changed(
    tx: &Transaction<'_>,
    now: &str,
    approval_id: &str,
    run_id: &str,
    state: &str,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::RunApprovalChanged(RunApprovalChanged {
            event_id: String::new(),
            approval_id: approval_id.to_string(),
            run_id: run_id.to_string(),
            state: state.to_string(),
            revision,
            occurred_at: String::new(),
        }),
    )
}

fn emit_stop_changed(
    tx: &Transaction<'_>,
    now: &str,
    stop_id: &str,
    run_id: &str,
    state: &str,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::RunStopChanged(RunStopChanged {
            event_id: String::new(),
            stop_id: stop_id.to_string(),
            run_id: run_id.to_string(),
            state: state.to_string(),
            revision,
            occurred_at: String::new(),
        }),
    )
}

fn emit_return_changed(
    tx: &Transaction<'_>,
    now: &str,
    return_id: &str,
    run_id: &str,
    state: &str,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::ToolReturnChanged(ToolReturnChanged {
            event_id: String::new(),
            return_id: return_id.to_string(),
            run_id: run_id.to_string(),
            state: state.to_string(),
            revision,
            occurred_at: String::new(),
        }),
    )
}

fn begin(db: &rusqlite::Connection) -> Result<Transaction<'_>, ApiError> {
    Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(db_err)
}

/// Apply one trusted receipt observation inside the caller's transaction.
fn apply_observation(
    tx: &Transaction<'_>,
    now: &str,
    obs: &ReceiptObservation,
) -> Result<ReceiptOutcome, ApiError> {
    let isolate = |reason: &str| {
        Ok(ReceiptOutcome {
            recorded: false,
            run: None,
            receipt: None,
            reason: Some(reason.to_string()),
        })
    };
    if obs.run_id.trim().is_empty() {
        return isolate("缺少尝试引用。");
    }
    let Some(run) = store::run(tx, &obs.run_id).map_err(db_err)? else {
        return isolate("尝试不存在，错配隔离不入账。");
    };
    if obs.source_id != run.source_id
        || obs.account_id != run.account_id
        || obs.profile_id != run.profile_id
        || obs.route_id != run.route_ref
        || obs.generation != run.generation
    {
        return isolate("来源、账户、档案、路由或代次与冻结值不符，错配隔离。");
    }
    if obs.target_version != run.target_version {
        return isolate("回执目标版本与冻结版本不符，错配隔离。");
    }
    if obs.event_id.trim().is_empty() || obs.evidence_id.trim().is_empty() {
        return isolate("回执缺少非空事件或证据依据。");
    }
    if obs.native_object_id.trim().is_empty() {
        return isolate("回执缺少原生对象引用。");
    }
    if !valid_kind(&obs.kind) {
        return isolate("未知回执类别。");
    }
    if parse_rfc3339_millis(&obs.observed_at).is_none() {
        return isolate("回执观察时间不是合法时间戳。");
    }
    if let Some(rv) = obs.run_revision {
        if rv != run.revision {
            return isolate("回执修订与当前尝试修订不符，旧修订不入新状态。");
        }
    }
    if let Some(existing) = store::receipt_by_key(
        tx,
        &obs.source_id,
        &obs.account_id,
        &obs.profile_id,
        &obs.native_object_id,
        &obs.event_id,
    )
    .map_err(db_err)?
    {
        if existing.run_id == obs.run_id
            && existing.target_version == obs.target_version
            && existing.kind == obs.kind
            && existing.evidence_id == obs.evidence_id
            && existing.observed_at == obs.observed_at
            && existing.native_run_id == obs.native_run_id
        {
            return isolate("同一来源事件同内容，忽略重复。");
        }
        return isolate("同一来源事件身份出现不同内容或归属，冲突隔离。");
    }
    if run.state == RUN_NOT_SENT || is_terminal(&run.state) {
        return isolate("已确定未发或终态不可被新回执覆盖。");
    }
    let (new_state, state_changed) = if run.state == RUN_ACCEPTED {
        match obs.kind.as_str() {
            KIND_PROGRESS => (RUN_ACCEPTED, false),
            KIND_SUCCEEDED | KIND_FAILED | KIND_INTERRUPTED => (obs.kind.as_str(), true),
            _ => return isolate("已受理回执不能回退或重复受理。"),
        }
    } else if run.state == RUN_UNKNOWN {
        match obs.kind.as_str() {
            KIND_ACCEPTED => (RUN_ACCEPTED, true),
            KIND_SUCCEEDED | KIND_FAILED | KIND_INTERRUPTED => (obs.kind.as_str(), true),
            KIND_NOT_SENT => (RUN_NOT_SENT, true),
            _ => return isolate("未知尝试不能直接记录进展。"),
        }
    } else {
        return isolate("尝试状态不可推进。");
    };
    let new_revision = run.revision + 1;
    let writer_held = if new_state == RUN_NOT_SENT {
        false
    } else if is_terminal(new_state) {
        store::pending_approval(tx, &run.id).map_err(db_err)?
    } else {
        run.writer_held
    };
    let receipt_id = store::next_id(tx, "receipt", "receipt").map_err(db_err)?;
    let receipt_row = store::ReceiptRow {
        id: receipt_id.clone(),
        run_id: run.id.clone(),
        source_id: run.source_id.clone(),
        account_id: run.account_id.clone(),
        profile_id: run.profile_id.clone(),
        native_object: obs.native_object_id.clone(),
        event_id: obs.event_id.clone(),
        target_version: run.target_version.clone(),
        kind: obs.kind.clone(),
        evidence_id: obs.evidence_id.clone(),
        observed_at: obs.observed_at.clone(),
        native_run_id: obs.native_run_id.clone(),
        run_revision: new_revision,
    };
    store::receipt_insert(tx, &receipt_row).map_err(db_err)?;
    store::run_update_state(
        tx,
        &run.id,
        new_state,
        new_revision,
        writer_held,
        obs.native_run_id.as_deref(),
        Some(now),
    )
    .map_err(db_err)?;
    if state_changed {
        emit_run_changed(
            tx,
            now,
            &run.id,
            new_state,
            Some(receipt_id.clone()),
            new_revision,
        )?;
    }
    emit_receipt_recorded(tx, now, &run.id, &receipt_id, new_revision)?;
    let updated = store::run(tx, &run.id).map_err(db_err)?.unwrap_or(run);
    Ok(ReceiptOutcome {
        recorded: true,
        run: Some(run_to_public(&updated)),
        receipt: Some(receipt_to_public(&receipt_row)),
        reason: None,
    })
}

/// True if another reconcile request for the same run/return is pending.
fn pending_reconcile(
    tx: &Transaction<'_>,
    action: &str,
    key: &str,
    value: &str,
) -> Result<bool, ApiError> {
    let mut stmt = tx
        .prepare("SELECT params FROM dispatch_request WHERE action=? AND outcome='pending'")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([action], |row| row.get::<_, String>(0))
        .map_err(db_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_err)?;
    for params in rows {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&params) {
            if json.get(key).and_then(|v| v.as_str()) == Some(value) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

impl<P, W> crate::Core<P, W> {
    /// Freeze one immutable execution scope preview. Trusted wiring (#66/#68/#69)
    /// supplies the verified actor, target version, content and route refs.
    pub fn execution_freeze_scope(
        &self,
        caller: &DispatchCaller,
        scope: &ExecutionScope,
        generation: i64,
    ) -> Result<ExecutionScope, ApiError> {
        require_perm(caller, "write")?;
        let required = [
            &scope.id,
            &scope.actor_id,
            &scope.origin_id,
            &scope.action,
            &scope.account_id,
            &scope.profile_id,
            &scope.target_id,
            &scope.target_version,
            &scope.content_ref,
            &scope.route_ref,
            &scope.limits_ref,
        ];
        if required.iter().any(|s| s.trim().is_empty()) {
            return Err(invalid("执行范围的必要字段必须非空。"));
        }
        if scope.revision < 1 || scope.capability_revision < 0 || generation < 1 {
            return Err(invalid("执行范围修订必须为正安全整数。"));
        }
        let expires_at_ms = parse_rfc3339_millis(&scope.expires_at)
            .ok_or_else(|| invalid("范围有效期必须是合法 RFC3339 时间戳。"))?;
        if scope.actor_id != caller.actor_id
            || scope.account_id != caller.account_id
            || scope.profile_id != caller.profile_id
            || caller.source_id.trim().is_empty()
        {
            return Err(hidden());
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if store::scope(&tx, &scope.id).map_err(db_err)?.is_some() {
            return Err(invalid("范围预览不可变；调整范围请生成新的 scopeId。"));
        }
        match store::generation(&tx, &scope.route_ref).map_err(db_err)? {
            Some(current) if current != generation => {
                return Err(stale("路由连接代次已变化，重新冻结范围。"));
            }
            Some(_) => {}
            None => store::generation_set(&tx, &scope.route_ref, generation).map_err(db_err)?,
        }
        let row = store::ScopeRow {
            id: scope.id.clone(),
            revision: scope.revision,
            actor_id: scope.actor_id.clone(),
            origin_id: scope.origin_id.clone(),
            action: scope.action.clone(),
            account_id: scope.account_id.clone(),
            profile_id: scope.profile_id.clone(),
            target_id: scope.target_id.clone(),
            target_version: scope.target_version.clone(),
            content_ref: scope.content_ref.clone(),
            route_ref: scope.route_ref.clone(),
            capability_revision: scope.capability_revision,
            limits_ref: scope.limits_ref.clone(),
            expires_at: scope.expires_at.clone(),
            expires_at_ms,
            source_id: caller.source_id.clone(),
            generation,
            approval_state: "none".to_string(),
        };
        store::scope_insert(&tx, &row).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(scope_to_public(&row))
    }

    /// Trusted seam: update the current version of an execution target. #74
    /// wires chat message revisions, material versions and deliveries here.
    pub fn execution_set_target_version(
        &self,
        target_id: &str,
        version: &str,
    ) -> Result<(), ApiError> {
        if target_id.trim().is_empty() || version.trim().is_empty() {
            return Err(invalid("目标标识与版本必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        store::target_set(&tx, target_id, version).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Trusted seam for #71/#74: freeze the direct parent/retry reference of
    /// an already registered run. No public action accepts parentRunId or
    /// retryOf; forged origins from page text never enter the facts.
    pub fn execution_link_run_origin(
        &self,
        child_run_id: &str,
        parent_run_id: &str,
        retry_of: Option<&str>,
    ) -> Result<(), ApiError> {
        if child_run_id.trim().is_empty() || parent_run_id.trim().is_empty() {
            return Err(invalid("子尝试与直接来源尝试标识必须非空。"));
        }
        if child_run_id == parent_run_id {
            return Err(target_mismatch("尝试不能作为自己的直接来源。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let child = store::run(&tx, child_run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let parent = store::run(&tx, parent_run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if child.source_id != parent.source_id
            || child.account_id != parent.account_id
            || child.profile_id != parent.profile_id
        {
            return Err(target_mismatch("来源尝试必须属于同一来源、账户与档案。"));
        }
        let effective_retry = match retry_of {
            Some(retry) => {
                if retry == child_run_id {
                    return Err(target_mismatch("重试出处不能指向自身。"));
                }
                let r = store::run(&tx, retry)
                    .map_err(db_err)?
                    .ok_or_else(|| target_mismatch("重试出处不存在。"))?;
                if r.source_id != child.source_id
                    || r.account_id != child.account_id
                    || r.profile_id != child.profile_id
                {
                    return Err(target_mismatch("重试出处必须属于同一来源、账户与档案。"));
                }
                Some(retry.to_string())
            }
            None => child.retry_of.clone(),
        };
        if let Some(existing) = child.retry_of.as_deref() {
            if effective_retry.as_deref() != Some(existing) {
                return Err(target_mismatch("已冻结的重试出处不可改写。"));
            }
        }
        if let Some(existing) = child.parent_run_id.as_deref() {
            if existing != parent_run_id {
                return Err(target_mismatch("子尝试已绑定另一个直接来源。"));
            }
        }
        // Cycle checks on both parent and retry chains.
        let mut cursor = Some(parent_run_id.to_string());
        for _ in 0..10_000 {
            let Some(id) = cursor else { break };
            if id == child_run_id {
                return Err(target_mismatch("父子来源链成环，拒绝绑定。"));
            }
            let next = store::run(&tx, &id)
                .map_err(db_err)?
                .and_then(|r| r.parent_run_id);
            cursor = next;
        }
        if let Some(retry) = effective_retry.as_deref() {
            let mut cursor = Some(retry.to_string());
            for _ in 0..10_000 {
                let Some(id) = cursor else { break };
                if id == child_run_id {
                    return Err(target_mismatch("重试出处链成环，拒绝绑定。"));
                }
                let next = store::run(&tx, &id)
                    .map_err(db_err)?
                    .and_then(|r| r.retry_of);
                cursor = next;
            }
        }
        if child.parent_run_id.as_deref() == Some(parent_run_id)
            && child.retry_of == effective_retry
        {
            tx.commit().map_err(db_err)?;
            return Ok(());
        }
        store::run_link_origin(&tx, child_run_id, parent_run_id, effective_retry.as_deref())
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Trusted seam (#74): bind NULL provenance fields once from verified
    /// chat/harness facts. Never rebinds a populated field to another value.
    pub fn execution_bind_run_context(
        &self,
        run_id: &str,
        context: &RunContext,
    ) -> Result<Run, ApiError> {
        for value in [
            &context.chat_id,
            &context.message_id,
            &context.session_id,
            &context.harness_id,
            &context.bot_id,
        ]
        .into_iter()
        .flatten()
        {
            if value.trim().is_empty() {
                return Err(invalid("Run 上下文标识必须非空。"));
            }
        }
        if context
            .delivery_ids
            .as_ref()
            .is_some_and(|ids| ids.iter().any(|id| id.trim().is_empty()))
        {
            return Err(invalid("Run deliveryIds 必须为非空引用。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let run = store::run(&tx, run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        fn merge(
            field: &str,
            current: &Option<String>,
            incoming: &Option<String>,
        ) -> Result<Option<String>, ApiError> {
            match (current.as_deref(), incoming.as_deref()) {
                (Some(old), Some(new)) if old != new => Err(target_mismatch(format!(
                    "Run {field} 已绑定其他来源，不可二次改绑。"
                ))),
                (Some(old), _) => Ok(Some(old.to_string())),
                (None, Some(new)) => Ok(Some(new.to_string())),
                (None, None) => Ok(None),
            }
        }
        let chat_id = merge("chatId", &run.chat_id, &context.chat_id)?;
        let message_id = merge("messageId", &run.message_id, &context.message_id)?;
        let session_id = merge("sessionId", &run.session_id, &context.session_id)?;
        let harness_id = merge("harnessId", &run.harness_id, &context.harness_id)?;
        let bot_id = merge("botId", &run.bot_id, &context.bot_id)?;
        let delivery_ids = match (&run.delivery_ids, &context.delivery_ids) {
            (Some(old), Some(new)) if old != new => {
                return Err(target_mismatch(
                    "Run deliveryIds 已绑定其他来源，不可二次改绑。",
                ));
            }
            (Some(old), _) => Some(old.clone()),
            (None, Some(new)) => Some(new.clone()),
            (None, None) => None,
        };
        tx.execute(
            "UPDATE dispatch_run SET chat_id=?2, message_id=?3, session_id=?4, harness_id=?5, bot_id=?6, delivery_ids=?7 WHERE id=?1",
            rusqlite::params![
                run_id,
                chat_id,
                message_id,
                session_id,
                harness_id,
                bot_id,
                delivery_ids.as_ref().map(|v| serde_json::to_string(v)).transpose().map_err(db_err)?,
            ],
        )
        .map_err(db_err)?;
        let updated = store::run(&tx, run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        tx.commit().map_err(db_err)?;
        Ok(run_to_public(&updated))
    }

    pub fn execution_register_route_generation(
        &self,
        route_ref: &str,
        generation: i64,
    ) -> Result<(), ApiError> {
        if route_ref.trim().is_empty() || generation < 1 {
            return Err(invalid("路由引用与代次非法。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        store::generation_set(&tx, route_ref, generation).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn execution_advance_route_generation(&self, route_ref: &str) -> Result<i64, ApiError> {
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let next = store::generation_advance(&tx, route_ref).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(next)
    }

    /// Trusted seam: register one independent read authority for external
    /// reconciliation. It never grants send rights.
    pub fn execution_register_read_grant(
        &self,
        id: &str,
        source_id: &str,
        account_id: &str,
        profile_id: &str,
        expires_at: &str,
    ) -> Result<(), ApiError> {
        if id.trim().is_empty()
            || source_id.trim().is_empty()
            || account_id.trim().is_empty()
            || profile_id.trim().is_empty()
        {
            return Err(invalid("读权标识、来源与账户必须非空。"));
        }
        let expires_at_ms = parse_rfc3339_millis(expires_at)
            .ok_or_else(|| invalid("读权有效期必须是合法 RFC3339 时间戳。"))?;
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if store::read_grant(&tx, id).map_err(db_err)?.is_some() {
            return Err(invalid("读权标识已存在。"));
        }
        store::read_grant_insert(
            &tx,
            &store::ReadGrantRow {
                id: id.to_string(),
                source_id: source_id.to_string(),
                account_id: account_id.to_string(),
                profile_id: profile_id.to_string(),
                expires_at: expires_at.to_string(),
                expires_at_ms,
                revoked: false,
                revision: 1,
            },
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn execution_revoke_read_grant(&self, id: &str) -> Result<bool, ApiError> {
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let changed = store::read_grant_revoke(&tx, id).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(changed)
    }

    /// Revoke every read grant for one `(source, account, profile)` subject in
    /// both read-grant tables atomically. Distinct from per-id revoke.
    pub fn execution_revoke_read_grants_for_subject(
        &self,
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
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let n = store::read_grant_revoke_subject(&tx, source_id, account_id, profile_id)
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(n)
    }

    /// Atomic single-use grant spend on a caller-owned transaction. Never
    /// opens a second connection; commits or rolls back with the caller's tx.
    pub fn execution_spend_grant_in_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        grant_id: &str,
        expected_revision: i64,
        run_id: &str,
    ) -> Result<(), ApiError> {
        if store::grant_spend(tx, grant_id, expected_revision, run_id).map_err(db_err)? {
            Ok(())
        } else {
            Err(spent_err())
        }
    }

    /// Trusted seam: optional remaining budget units for one scope. Absence
    /// means the wiring does not meter this scope; presence is enforced
    /// atomically with the single send registration.
    /// Trusted seam: set a shared budget pool's remaining attempts. Multiple
    /// scopes bound to one pool share this single counter.
    pub fn execution_set_budget_pool(&self, pool_id: &str, remaining: i64) -> Result<(), ApiError> {
        if pool_id.trim().is_empty() || remaining < 0 {
            return Err(invalid("共享额度池标识非空且剩余次数非负。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        tx.execute(
            "INSERT INTO dispatch_budget_pool VALUES(?1, ?2) ON CONFLICT(pool_id) DO UPDATE SET remaining=excluded.remaining",
            rusqlite::params![pool_id, remaining],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Bind a scope to a shared budget pool (or unbind with None pool_id).
    pub fn execution_bind_scope_pool(
        &self,
        scope_id: &str,
        pool_id: Option<&str>,
    ) -> Result<(), ApiError> {
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if store::scope(&tx, scope_id).map_err(db_err)?.is_none() {
            return Err(hidden());
        }
        match pool_id {
            Some(pid) if !pid.trim().is_empty() => {
                tx.execute(
                    "INSERT INTO dispatch_scope_pool VALUES(?1, ?2) ON CONFLICT(scope_id) DO UPDATE SET pool_id=excluded.pool_id",
                    rusqlite::params![scope_id, pid],
                )
                .map_err(db_err)?;
            }
            _ => {
                tx.execute(
                    "DELETE FROM dispatch_scope_pool WHERE scope_id=?1",
                    [scope_id],
                )
                .map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn execution_set_scope_limit(
        &self,
        scope_id: &str,
        remaining: i64,
    ) -> Result<(), ApiError> {
        if remaining < 0 {
            return Err(invalid("剩余限额不能为负。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if store::scope(&tx, scope_id).map_err(db_err)?.is_none() {
            return Err(hidden());
        }
        store::scope_limit_set(&tx, scope_id, remaining).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// ReadExecutionScope (read/read).
    pub fn execution_read_scope(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReadExecutionScope,
    ) -> Result<ScopeView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "read")?;
        store::ensure(&self.db).map_err(db_err)?;
        let scope = store::scope(&self.db, &req.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !visible_scope(caller, &scope) {
            return Err(hidden());
        }
        let grants = store::grants_for_scope(&self.db, &scope.id).map_err(db_err)?;
        let mut limitations = Vec::new();
        if passed(now_ms, scope.expires_at_ms) {
            limitations.push("scope_expired".to_string());
        }
        match scope.approval_state.as_str() {
            "pending" => limitations.push("awaiting_approval".to_string()),
            "denied" => limitations.push("approval_denied".to_string()),
            "none" => limitations.push("approval_not_requested".to_string()),
            _ => {}
        }
        if grants.is_empty() {
            limitations.push("no_grant".to_string());
        }
        for grant in &grants {
            if grant.revoked {
                limitations.push(format!("grant_revoked:{}", grant.id));
            } else if passed(now_ms, grant.expires_at_ms) {
                limitations.push(format!("grant_expired:{}", grant.id));
            } else if grant.spent_by.is_some() {
                limitations.push(format!("grant_spent:{}", grant.id));
            }
        }
        Ok(ScopeView {
            scope: scope_to_public(&scope),
            pending_approval: scope.approval_state == "pending",
            approved: scope.approval_state == "approved",
            grants: grants.iter().map(grant_to_public).collect(),
            differences: vec![
                format!("action:{}", scope.action),
                format!("target:{}@{}", scope.target_id, scope.target_version),
                format!("content:{}", scope.content_ref),
                format!("route:{}", scope.route_ref),
            ],
            limitations,
        })
    }

    /// ReadRun (read/read). Local only; no external effect.
    pub fn execution_read_run(
        &self,
        caller: &DispatchCaller,
        req: &ReadRun,
    ) -> Result<ReadRunView, ApiError> {
        require_perm(caller, "read")?;
        store::ensure(&self.db).map_err(db_err)?;
        let selectors = [
            req.request_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            req.run_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            req.message_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ];
        let chosen: Vec<&str> = selectors.iter().flatten().copied().collect();
        if chosen.len() != 1 {
            return Err(invalid("ReadRun 需要 requestId、runId、messageId 三选一。"));
        }
        let allowed = vec!["ReadRun".to_string(), "ReadExecutionScope".to_string()];
        let mut missing = Vec::new();
        let mut rows: Vec<store::RunRow> = Vec::new();
        if let Some(request_id) = selectors[0] {
            if let Some(row) = store::request(&self.db, request_id).map_err(db_err)? {
                let same_subject = row.source_id == caller.source_id
                    && row.account_id == caller.account_id
                    && row.profile_id == caller.profile_id
                    && (caller.manager || row.actor_id == caller.actor_id);
                if same_subject && row.action == "SubmitRun" && row.outcome != "pending" {
                    if let Ok(id) = replay_id(&row.outcome) {
                        if let Some(run) = store::run(&self.db, &id).map_err(db_err)? {
                            if visible_run(caller, &run) {
                                rows.push(run);
                            }
                        }
                    }
                }
            }
            if rows.is_empty() {
                missing.push("requestId".to_string());
            }
        } else if let Some(run_id) = selectors[1] {
            if let Some(run) = store::run(&self.db, run_id).map_err(db_err)? {
                if visible_run(caller, &run) {
                    rows.push(run);
                    for follow in store::followup_runs(&self.db, run_id).map_err(db_err)? {
                        if visible_run(caller, &follow) {
                            rows.push(follow);
                        }
                    }
                }
            }
            if rows.is_empty() {
                missing.push("runId".to_string());
            }
        } else if let Some(message_id) = selectors[2] {
            for run in store::runs_by_message(&self.db, message_id).map_err(db_err)? {
                if visible_run(caller, &run) {
                    rows.push(run);
                }
            }
            if rows.is_empty() {
                missing.push("messageId".to_string());
            }
        }
        Ok(ReadRunView {
            runs: rows.iter().map(run_to_public).collect(),
            missing,
            allowed,
        })
    }

    /// RequestExecutionApproval (write/write).
    pub fn execution_request_approval(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &RequestExecutionApproval,
    ) -> Result<ApprovalRequestView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "write")?;
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let scope = store::scope(&tx, &req.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !visible_scope(caller, &scope) || caller.actor_id != scope.actor_id {
            return Err(hidden());
        }
        if req.expected_revision != scope.revision {
            return Err(stale("预期修订与当前范围修订不符。"));
        }
        if passed(now_ms, scope.expires_at_ms) {
            return Err(expired("范围已过有效期，重新预览并申请。"));
        }
        let current = store::target_version(&tx, &scope.target_id).map_err(db_err)?;
        if current.as_deref() != Some(scope.target_version.as_str()) {
            return Err(stale("目标版本已变化或无法核实。"));
        }
        let params = fingerprint(&serde_json::json!({
            "scopeId": req.scope_id,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(
            &tx,
            &req.request_id,
            "RequestExecutionApproval",
            caller,
            &params,
        )? {
            Dedup::Pending => return Err(uncertain("上次同标识请求状态不明。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let scope = store::scope(&tx, &id).map_err(db_err)?.ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(ApprovalRequestView {
                    request_id: req.request_id.clone(),
                    scope_id: scope.id.clone(),
                    scope_revision: scope.revision,
                    state: scope.approval_state.clone(),
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        match scope.approval_state.as_str() {
            "approved" => return Err(invalid("该范围已批准，不重复申请。")),
            "denied" => return Err(invalid("该范围已被拒绝，需新预览。")),
            "pending" => {}
            _ => store::scope_set_approval_state(&tx, &scope.id, "pending").map_err(db_err)?,
        }
        insert_request(
            &tx,
            &req.request_id,
            "RequestExecutionApproval",
            caller,
            &params,
            &ok_outcome("scope", &scope.id),
        )?;
        tx.commit().map_err(db_err)?;
        Ok(ApprovalRequestView {
            request_id: req.request_id.clone(),
            scope_id: scope.id,
            scope_revision: scope.revision,
            state: "pending".to_string(),
            replayed: false,
        })
    }

    /// DecideExecutionGrant (approve/approve). Only the actor can decide;
    /// denial never spends or applies, approval issues one single-purpose grant.
    pub fn execution_decide_grant(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &DecideExecutionGrant,
    ) -> Result<GrantDecisionView, ApiError> {
        let now_ms = parse_now(now)?;
        if caller.manager {
            return Err(not_permitted("manager 不能代他人批准许可。"));
        }
        require_perm(caller, "approve")?;
        if req.decision != DECISION_ALLOW && req.decision != DECISION_DENY {
            return Err(invalid("decision 只能是 allow 或 deny。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let scope = store::scope(&tx, &req.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if caller.source_id != scope.source_id
            || caller.account_id != scope.account_id
            || caller.profile_id != scope.profile_id
            || caller.actor_id != scope.actor_id
        {
            return Err(hidden());
        }
        if req.expected_revision != scope.revision {
            return Err(stale("预期修订与当前范围修订不符。"));
        }
        if passed(now_ms, scope.expires_at_ms) {
            return Err(expired("范围已过有效期，重新预览后再决定。"));
        }
        let current = store::target_version(&tx, &scope.target_id).map_err(db_err)?;
        if current.as_deref() != Some(scope.target_version.as_str()) {
            return Err(stale("目标版本已变化或无法核实。"));
        }
        let params = fingerprint(&serde_json::json!({
            "scopeId": req.scope_id,
            "expectedRevision": req.expected_revision,
            "decision": req.decision,
        }))?;
        match check_request(
            &tx,
            &req.request_id,
            "DecideExecutionGrant",
            caller,
            &params,
        )? {
            Dedup::Pending => return Err(uncertain("上次同标识决定状态不明。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let scope = store::scope(&tx, &req.scope_id)
                    .map_err(db_err)?
                    .ok_or_else(hidden)?;
                let granted = scope.approval_state == "approved";
                let grant = if granted {
                    store::grant(&tx, &id)
                        .map_err(db_err)?
                        .as_ref()
                        .map(grant_to_public)
                } else {
                    None
                };
                let decision = if granted {
                    DECISION_ALLOW
                } else {
                    DECISION_DENY
                };
                tx.commit().map_err(db_err)?;
                return Ok(GrantDecisionView {
                    scope_id: scope.id,
                    scope_revision: scope.revision,
                    decision: decision.to_string(),
                    grant,
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        if scope.approval_state != "none" && scope.approval_state != "pending" {
            return Err(target_mismatch("该范围修订已有决定，不重复决定。"));
        }
        if req.decision == DECISION_DENY {
            store::scope_set_approval_state(&tx, &scope.id, "denied").map_err(db_err)?;
            insert_request(
                &tx,
                &req.request_id,
                "DecideExecutionGrant",
                caller,
                &params,
                &ok_outcome("scope", &scope.id),
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(GrantDecisionView {
                scope_id: scope.id,
                scope_revision: scope.revision,
                decision: DECISION_DENY.to_string(),
                grant: None,
                replayed: false,
            });
        }
        let grant_id = store::next_id(&tx, "grant", "grant").map_err(db_err)?;
        let grant = store::GrantRow {
            id: grant_id.clone(),
            revision: 1,
            scope_id: scope.id.clone(),
            scope_revision: scope.revision,
            authority_id: caller.actor_id.clone(),
            permission: scope_permission(&scope.action).to_string(),
            expires_at: scope.expires_at.clone(),
            expires_at_ms: scope.expires_at_ms,
            revoked: false,
            spent_by: None,
        };
        store::grant_insert(&tx, &grant).map_err(db_err)?;
        store::scope_set_approval_state(&tx, &scope.id, "approved").map_err(db_err)?;
        emit_grant_changed(&tx, now, &grant.id, 1)?;
        insert_request(
            &tx,
            &req.request_id,
            "DecideExecutionGrant",
            caller,
            &params,
            &ok_outcome("grant", &grant.id),
        )?;
        tx.commit().map_err(db_err)?;
        Ok(GrantDecisionView {
            scope_id: scope.id,
            scope_revision: scope.revision,
            decision: DECISION_ALLOW.to_string(),
            grant: Some(grant_to_public(&grant)),
            replayed: false,
        })
    }

    /// RevokeExecutionGrant (write/write). The actor or an authorized manager
    /// may revoke; spent facts are preserved and the revision increments.
    pub fn execution_revoke_grant(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &RevokeExecutionGrant,
    ) -> Result<GrantRevokeView, ApiError> {
        let _now_ms = parse_now(now)?;
        require_perm(caller, "write")?;
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let grant = store::grant(&tx, &req.grant_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let scope = store::scope(&tx, &grant.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if caller.source_id != scope.source_id
            || caller.account_id != scope.account_id
            || caller.profile_id != scope.profile_id
            || (!caller.manager && caller.actor_id != scope.actor_id)
        {
            return Err(hidden());
        }
        let params = fingerprint(&serde_json::json!({
            "grantId": req.grant_id,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(
            &tx,
            &req.request_id,
            "RevokeExecutionGrant",
            caller,
            &params,
        )? {
            Dedup::Pending => return Err(uncertain("上次同标识撤权状态不明。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let grant = store::grant(&tx, &id).map_err(db_err)?.ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(GrantRevokeView {
                    grant: grant_to_public(&grant),
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        if req.expected_revision != grant.revision {
            return Err(stale("预期修订与当前许可修订不符。"));
        }
        if grant.revoked {
            return Err(target_mismatch("许可已撤回，不重复撤回。"));
        }
        let Some(new_revision) =
            store::grant_revoke(&tx, &grant.id, grant.revision).map_err(db_err)?
        else {
            return Err(stale("许可修订已变化，重读后再撤回。"));
        };
        let updated = store::grant(&tx, &grant.id)
            .map_err(db_err)?
            .unwrap_or(grant);
        emit_grant_changed(&tx, now, &updated.id, new_revision)?;
        insert_request(
            &tx,
            &req.request_id,
            "RevokeExecutionGrant",
            caller,
            &params,
            &ok_outcome("grant", &updated.id),
        )?;
        tx.commit().map_err(db_err)?;
        // Revocation keeps spent facts; it never pretends to interrupt runs.
        Ok(GrantRevokeView {
            grant: grant_to_public(&updated),
            replayed: false,
        })
    }

    /// SubmitRun (dispatch/execute). Persist grant spend, writer lock, request
    /// ledger and run (unknown) in one transaction before any external call.
    pub fn execution_submit_run(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        port: &mut dyn ExecutionPort,
    ) -> Result<SubmitView, ApiError> {
        self.execution_submit_run_impl(caller, now, req, port, None, None)
    }

    /// Internal bridge for chat: the caller's own `chat_attempts` row was
    /// already committed atomically by chat, so exclude ONLY that chat request
    /// from the cross-ledger check (all other chat/dispatch/#13 writers block).
    pub(crate) fn execution_submit_run_for_chat(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        port: &mut dyn ExecutionPort,
        meta: &ChatRunLinkMeta<'_>,
    ) -> Result<SubmitView, ApiError> {
        self.execution_submit_run_impl(
            caller,
            now,
            req,
            port,
            Some(meta.chat_request_id),
            Some(meta),
        )
    }

    fn execution_submit_run_impl(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        port: &mut dyn ExecutionPort,
        exclude_chat_request: Option<&str>,
        chat_meta: Option<&ChatRunLinkMeta<'_>>,
    ) -> Result<SubmitView, ApiError> {
        let now_ms = parse_now(now)?;
        if caller.manager {
            return Err(not_permitted("manager 不能代他人执行提交。"));
        }
        require_perm(caller, "execute")?;
        if req.request_id.trim().is_empty() {
            return Err(invalid("requestId 必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let scope = store::scope(&tx, &req.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !visible_scope(caller, &scope) || caller.actor_id != scope.actor_id {
            return Err(hidden());
        }
        if !scope.content_ref.trim().is_empty() && !caller.has("disclose") {
            return Err(not_permitted("向外发送内容需要独立的 disclose 许可。"));
        }
        let params = fingerprint(&serde_json::json!({
            "scopeId": req.scope_id,
            "expectedRevision": req.expected_revision,
        }))?;
        // Permission checks ran first; now the ledger can replay safely.
        if let Some(row) = store::request(&tx, &req.request_id).map_err(db_err)? {
            if row.action != "SubmitRun"
                || row.source_id != caller.source_id
                || row.actor_id != caller.actor_id
                || row.account_id != caller.account_id
                || row.profile_id != caller.profile_id
                || row.params != params
            {
                return Err(request_mismatch());
            }
            if row.outcome == "pending" {
                return Err(uncertain("上次同标识提交状态不明，不重复派发。"));
            }
            let id = replay_id(&row.outcome)?;
            let run = store::run(&tx, &id).map_err(db_err)?.ok_or_else(hidden)?;
            if !visible_run(caller, &run) {
                return Err(hidden());
            }
            let grant = store::grant(&tx, &run.grant_id)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            if grant.revoked {
                return Err(withdrawn("许可已撤回，不返回旧提交结果。"));
            }
            tx.commit().map_err(db_err)?;
            return Ok(SubmitView {
                run: run_to_public(&run),
                replayed: true,
            });
        }
        if req.expected_revision != scope.revision {
            return Err(stale("预期修订与当前范围修订不符。"));
        }
        if passed(now_ms, scope.expires_at_ms) {
            return Err(expired("范围已过有效期，重新预览并获批。"));
        }
        let current = store::target_version(&tx, &scope.target_id).map_err(db_err)?;
        if current.as_deref() != Some(scope.target_version.as_str()) {
            return Err(stale("目标版本已变化或无法核实。"));
        }
        let grant = store::grant_for_scope(&tx, &scope.id, scope.revision)
            .map_err(db_err)?
            .ok_or_else(|| not_permitted("该范围尚无有效许可。"))?;
        if grant.permission != "execute" {
            return Err(not_permitted("许可目的不是 execute，不能提交执行。"));
        }
        if grant.revoked {
            return Err(withdrawn("许可已撤回，停止提交。"));
        }
        if passed(now_ms, grant.expires_at_ms) {
            return Err(expired("许可已过有效期，不恢复旧批准。"));
        }
        if grant.spent_by.is_some() {
            return Err(spent_err());
        }
        let pool_id: Option<String> = tx
            .query_row(
                "SELECT pool_id FROM dispatch_scope_pool WHERE scope_id=?1",
                [&scope.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if let Some(pid) = pool_id.as_deref() {
            let rem: Option<i64> = tx
                .query_row(
                    "SELECT remaining FROM dispatch_budget_pool WHERE pool_id=?1",
                    [pid],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            if rem.unwrap_or(0) <= 0 {
                return Err(not_permitted("超出已批准共享限额。"));
            }
        } else if let Some(remaining) = store::scope_limit(&tx, &scope.id).map_err(db_err)? {
            if remaining <= 0 {
                return Err(not_permitted("超出已批准限额。"));
            }
        }
        if store::writer_by_route(
            &tx,
            &scope.source_id,
            &scope.account_id,
            &scope.profile_id,
            &scope.route_ref,
        )
        .map_err(db_err)?
        {
            return Err(busy());
        }
        if store::writer_by_action(
            &tx,
            &scope.source_id,
            &scope.account_id,
            &scope.profile_id,
            &scope.action,
        )
        .map_err(db_err)?
        {
            return Err(busy());
        }
        if crate::ledger::cross_writer_busy_excluding(
            &tx,
            &scope.source_id,
            &scope.account_id,
            &scope.profile_id,
            &scope.route_ref,
            None,
            exclude_chat_request,
        )
        .map_err(db_err)?
        {
            return Err(busy());
        }
        let run_id = store::next_id(&tx, "run", "run").map_err(db_err)?;
        self.execution_spend_grant_in_tx(&tx, &grant.id, grant.revision, &run_id)?;
        if let Some(pid) = pool_id.as_deref() {
            if tx
                .execute(
                    "UPDATE dispatch_budget_pool SET remaining=remaining-1 WHERE pool_id=?1 AND remaining>=1",
                    rusqlite::params![pid],
                )
                .map_err(db_err)?
                != 1
            {
                return Err(not_permitted("超出已批准共享限额。"));
            }
        } else if store::scope_limit(&tx, &scope.id)
            .map_err(db_err)?
            .is_some()
            && !store::scope_limit_decrement(&tx, &scope.id, 1).map_err(db_err)?
        {
            return Err(not_permitted("超出已批准限额。"));
        }
        let run = store::RunRow {
            id: run_id.clone(),
            request_id: req.request_id.clone(),
            revision: 1,
            state: RUN_UNKNOWN.to_string(),
            actor_id: scope.actor_id.clone(),
            scope_id: scope.id.clone(),
            grant_id: grant.id.clone(),
            target_version: scope.target_version.clone(),
            origin_id: scope.origin_id.clone(),
            message_id: chat_meta.map(|m| m.message_id.to_string()),
            chat_id: chat_meta.map(|m| m.chat_id.to_string()),
            session_id: None,
            harness_id: chat_meta.map(|m| m.harness_id.to_string()),
            bot_id: None,
            parent_run_id: None,
            retry_of: None,
            delivery_ids: None,
            native_run_id: None,
            checked_at: None,
            source_id: scope.source_id.clone(),
            account_id: scope.account_id.clone(),
            profile_id: scope.profile_id.clone(),
            route_ref: scope.route_ref.clone(),
            generation: scope.generation,
            action: scope.action.clone(),
            created_at: now.to_string(),
            writer_held: true,
        };
        store::run_insert(&tx, &run).map_err(db_err)?;
        if let Some(meta) = chat_meta {
            // Same-transaction link: never overwrite a link to a different run.
            // A conflict fails this transaction and rolls back grant spend and Run insert.
            let existing: Option<String> = tx
                .query_row(
                    "SELECT run_id FROM compose_attempt_link WHERE chat_request_id=?1",
                    [meta.chat_request_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            if let Some(existing_id) = existing {
                if existing_id != run.id {
                    return Err(request_mismatch());
                }
            } else {
                tx.execute(
                    "INSERT INTO compose_attempt_link(chat_request_id, run_id, grant_id, scope_id, dispatch_request_id)
                     VALUES(?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![meta.chat_request_id, run.id, grant.id, scope.id, req.request_id],
                )
                .map_err(db_err)?;
            }
        }
        emit_run_changed(&tx, now, &run.id, RUN_UNKNOWN, None, 1)?;
        insert_request(
            &tx,
            &req.request_id,
            "SubmitRun",
            caller,
            &params,
            &ok_outcome("run", &run.id),
        )?;
        tx.commit().map_err(db_err)?;

        // External phase: the transaction is committed, so a crash from here
        // on can only recover through the unknown attempt.
        let acquire = AcquireRequest {
            run_id: run.id.clone(),
            scope_id: scope.id.clone(),
            grant_id: grant.id.clone(),
            source_id: scope.source_id.clone(),
            account_id: scope.account_id.clone(),
            profile_id: scope.profile_id.clone(),
            route_ref: scope.route_ref.clone(),
            generation: scope.generation,
            target_id: scope.target_id.clone(),
            target_version: scope.target_version.clone(),
            content_ref: scope.content_ref.clone(),
            capability_revision: scope.capability_revision,
            limits_ref: scope.limits_ref.clone(),
        };
        let Some(lease) = port.acquire(&acquire) else {
            return self.finish_not_sent(&run.id, now, "acquire-failed");
        };
        enum LeaseOutcome {
            NotSent(String),
            KeepUnknown,
            DoneSend(SendAck),
        }
        let lease_result: Result<LeaseOutcome, ApiError> = (|| {
            if !self.execution_send_authority_holds(&run.id, &scope.id, &grant.id, now_ms)? {
                return Ok(LeaseOutcome::NotSent(
                    "authority-lost-before-send".to_string(),
                ));
            }
            match port.start(
                &lease,
                &StartRequest {
                    run_id: run.id.clone(),
                    route_ref: scope.route_ref.clone(),
                    generation: scope.generation,
                    amount: 1,
                },
            ) {
                StartAck::Started => {}
                StartAck::ZeroSend(reason) => {
                    let reason = if reason.trim().is_empty() {
                        "start-refused".to_string()
                    } else {
                        reason
                    };
                    return Ok(LeaseOutcome::NotSent(reason));
                }
            }
            // Loss of authority after `Started` keeps the run unknown and never
            // sends; the lease is still always released below.
            if !self.execution_send_authority_holds(&run.id, &scope.id, &grant.id, now_ms)? {
                return Ok(LeaseOutcome::KeepUnknown);
            }
            Ok(LeaseOutcome::DoneSend(port.send(
                &lease,
                &SendRequest {
                    run_id: run.id.clone(),
                    route_ref: scope.route_ref.clone(),
                    generation: scope.generation,
                    target_id: scope.target_id.clone(),
                    target_version: scope.target_version.clone(),
                    content_ref: scope.content_ref.clone(),
                },
            )))
        })();
        port.release(&lease);
        match lease_result? {
            LeaseOutcome::NotSent(reason) => {
                return self.finish_not_sent(&run.id, now, &reason);
            }
            LeaseOutcome::KeepUnknown => {}
            LeaseOutcome::DoneSend(ack) => match ack {
                SendAck::Unknown => {}
                SendAck::ZeroSend(reason) => {
                    let reason = if reason.trim().is_empty() {
                        "send-refused-zero-send".to_string()
                    } else {
                        reason
                    };
                    return self.finish_not_sent(&run.id, now, &reason);
                }
                SendAck::Observed(obs) => {
                    self.execution_observe_receipt(now, &obs)?;
                }
            },
        }
        let current = store::run(&self.db, &run.id)
            .map_err(db_err)?
            .ok_or_else(|| unavailable("尝试记录丢失。"))?;
        Ok(SubmitView {
            run: run_to_public(&current),
            replayed: false,
        })
    }

    /// Fresh-transaction send authority re-check used after acquire and again
    /// after start, right before the single send. Loss of grant, scope,
    /// target, connection generation or the logical writer fails closed.
    fn execution_send_authority_holds(
        &self,
        run_id: &str,
        scope_id: &str,
        grant_id: &str,
        now_ms: i64,
    ) -> Result<bool, ApiError> {
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let Some(current_run) = store::run(&tx, run_id).map_err(db_err)? else {
            tx.commit().map_err(db_err)?;
            return Err(unavailable("尝试记录丢失。"));
        };
        let Some(current_scope) = store::scope(&tx, scope_id).map_err(db_err)? else {
            tx.commit().map_err(db_err)?;
            return Err(unavailable("范围记录丢失。"));
        };
        let Some(current_grant) = store::grant(&tx, grant_id).map_err(db_err)? else {
            tx.commit().map_err(db_err)?;
            return Err(unavailable("许可记录丢失。"));
        };
        let target = store::target_version(&tx, &current_scope.target_id).map_err(db_err)?;
        let generation = store::generation(&tx, &current_scope.route_ref)
            .map_err(db_err)?
            .unwrap_or(current_scope.generation);
        let holds = current_run.state == RUN_UNKNOWN
            && current_run.writer_held
            && current_run.generation == current_scope.generation
            && current_run.grant_id == current_grant.id
            && current_grant.scope_id == current_scope.id
            && current_grant.scope_revision == current_scope.revision
            && current_grant.permission == "execute"
            && current_grant.spent_by.as_deref() == Some(current_run.id.as_str())
            && !current_grant.revoked
            && !passed(now_ms, current_grant.expires_at_ms)
            && !passed(now_ms, current_scope.expires_at_ms)
            && target.as_deref() == Some(current_scope.target_version.as_str())
            && generation == current_scope.generation;
        tx.commit().map_err(db_err)?;
        Ok(holds)
    }

    fn finish_not_sent(
        &self,
        run_id: &str,
        now: &str,
        reason: &str,
    ) -> Result<SubmitView, ApiError> {
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let Some(run) = store::run(&tx, run_id).map_err(db_err)? else {
            return Err(unavailable("尝试记录丢失。"));
        };
        if run.state != RUN_UNKNOWN {
            tx.commit().map_err(db_err)?;
            return Ok(SubmitView {
                run: run_to_public(&run),
                replayed: false,
            });
        }
        let new_revision = run.revision + 1;
        let receipt_id = store::next_id(&tx, "receipt", "receipt").map_err(db_err)?;
        let evidence = if reason.trim().is_empty() {
            "zero-send"
        } else {
            reason.trim()
        };
        let receipt = store::ReceiptRow {
            id: receipt_id.clone(),
            run_id: run.id.clone(),
            source_id: run.source_id.clone(),
            account_id: run.account_id.clone(),
            profile_id: run.profile_id.clone(),
            native_object: run.id.clone(),
            event_id: format!("not-sent-{}", run.id),
            target_version: run.target_version.clone(),
            kind: KIND_NOT_SENT.to_string(),
            evidence_id: evidence.to_string(),
            observed_at: now.to_string(),
            native_run_id: None,
            run_revision: new_revision,
        };
        store::receipt_insert(&tx, &receipt).map_err(db_err)?;
        store::run_update_state(
            &tx,
            &run.id,
            RUN_NOT_SENT,
            new_revision,
            false,
            None,
            Some(now),
        )
        .map_err(db_err)?;
        emit_run_changed(
            &tx,
            now,
            &run.id,
            RUN_NOT_SENT,
            Some(receipt_id.clone()),
            new_revision,
        )?;
        emit_receipt_recorded(&tx, now, &run.id, &receipt_id, new_revision)?;
        tx.commit().map_err(db_err)?;
        let updated = store::run(&self.db, &run.id)
            .map_err(db_err)?
            .ok_or_else(|| unavailable("尝试记录丢失。"))?;
        Ok(SubmitView {
            run: run_to_public(&updated),
            replayed: false,
        })
    }

    /// Trusted adapter seam: record one receipt observation. Mismatched or
    /// stale proofs are isolated without touching local state.
    pub fn execution_observe_receipt(
        &self,
        now: &str,
        obs: &ReceiptObservation,
    ) -> Result<ReceiptOutcome, ApiError> {
        let _ = parse_now(now)?;
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let outcome = apply_observation(&tx, now, obs)?;
        tx.commit().map_err(db_err)?;
        Ok(outcome)
    }

    /// ReconcileRun (query/external_read). One registered Q can cause at most
    /// one external lookup; revoked/expired/no-path/ownership failures zero it.
    pub fn execution_reconcile_run(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReconcileRun,
        port: &mut dyn ReconcilePort,
    ) -> Result<ReconcileView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "read")?;
        require_perm(caller, "external_read")?;
        if req.request_id.trim().is_empty() {
            return Err(invalid("requestId 必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let run = store::run(&tx, &req.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !visible_run(caller, &run) {
            return Err(hidden());
        }
        // Independent read authority; checked before the dedup cache.
        match store::read_grant_effective(
            &tx,
            &run.source_id,
            &run.account_id,
            &run.profile_id,
            now_ms,
        )
        .map_err(db_err)?
        {
            None => return Err(not_permitted("缺少独立的外部核对读权。")),
            Some(grant) if grant.revoked => {
                return Err(withdrawn("读权已撤回，停止核对并零查询。"));
            }
            Some(grant) if passed(now_ms, grant.expires_at_ms) => {
                return Err(expired("读权已过期，不延长权限。"));
            }
            Some(_) => {}
        }
        let grant = store::grant(&tx, &run.grant_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if grant.revoked {
            return Err(withdrawn("许可已撤回，停止核对并零查询。"));
        }
        let params = fingerprint(&serde_json::json!({
            "runId": req.run_id,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(&tx, &req.request_id, "ReconcileRun", caller, &params)? {
            Dedup::Pending => {
                return Err(uncertain("上次同标识核对中断，结果未知，禁止重复外调。"))
            }
            Dedup::Replay(outcome) => {
                if outcome == "pending" {
                    return Err(uncertain("上次同标识核对中断，结果未知，禁止重复外调。"));
                }
                let id = replay_id(&outcome)?;
                let current = store::run(&tx, &id).map_err(db_err)?.ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(ReconcileView {
                    run: run_to_public(&current),
                    queried: false,
                    replayed: true,
                    reason: Some("重复核对标识只重读本地结果。".to_string()),
                });
            }
            Dedup::None => {}
        }
        if req.expected_revision != run.revision {
            return Err(stale("预期修订与当前尝试修订不符，零查询。"));
        }
        // Accepted or terminal attempts are never queried again.
        if run.state != RUN_UNKNOWN {
            insert_request(
                &tx,
                &req.request_id,
                "ReconcileRun",
                caller,
                &params,
                &ok_outcome("run", &run.id),
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(ReconcileView {
                run: run_to_public(&run),
                queried: false,
                replayed: false,
                reason: Some("已受理或终态不再核对受理。".to_string()),
            });
        }
        let scope = store::scope(&tx, &run.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let current = store::target_version(&tx, &scope.target_id).map_err(db_err)?;
        if current.as_deref() != Some(scope.target_version.as_str()) {
            return Err(stale("冻结目标版本已变化，零查询。"));
        }
        let generation = store::generation(&tx, &run.route_ref)
            .map_err(db_err)?
            .unwrap_or(scope.generation);
        if generation != run.generation {
            return Err(stale("连接或实例代次已变化，零查询。"));
        }
        if pending_reconcile(&tx, "ReconcileRun", "runId", &run.id)? {
            return Err(uncertain("该尝试已有核对在途，合并或拒绝重复查询。"));
        }
        let lookup = ReconcileRequest {
            run_id: run.id.clone(),
            scope_id: scope.id.clone(),
            grant_id: run.grant_id.clone(),
            source_id: run.source_id.clone(),
            account_id: run.account_id.clone(),
            profile_id: run.profile_id.clone(),
            route_ref: run.route_ref.clone(),
            generation: run.generation,
            target_id: scope.target_id.clone(),
            target_version: scope.target_version.clone(),
            content_ref: scope.content_ref.clone(),
            origin_id: scope.origin_id.clone(),
        };
        if !port.supports_reconcile(&lookup) {
            tx.commit().map_err(db_err)?;
            return Ok(ReconcileView {
                run: run_to_public(&run),
                queried: false,
                replayed: false,
                reason: Some("适配器不能证明无副作用核对路径，零查询。".to_string()),
            });
        }
        insert_request(
            &tx,
            &req.request_id,
            "ReconcileRun",
            caller,
            &params,
            "pending",
        )?;
        tx.commit().map_err(db_err)?;

        let observation = port.lookup(&lookup);

        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if let Some(obs) = observation {
            let _ = apply_observation(&tx, now, &obs)?;
        }
        store::request_finish(&tx, &req.request_id, &ok_outcome("run", &run.id)).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        let current = store::run(&self.db, &run.id)
            .map_err(db_err)?
            .ok_or_else(|| unavailable("尝试记录丢失。"))?;
        Ok(ReconcileView {
            run: run_to_public(&current),
            queried: true,
            replayed: false,
            reason: None,
        })
    }

    /// Trusted adapter seam: record one pending native run approval.
    pub fn execution_record_run_approval(
        &self,
        now: &str,
        obs: &RunApprovalObservation,
    ) -> Result<RunApproval, ApiError> {
        let now_ms = parse_now(now)?;
        if obs.run_id.trim().is_empty()
            || obs.route_id.trim().is_empty()
            || obs.item_id.trim().is_empty()
            || obs.native_approval_id.trim().is_empty()
            || obs.scope_id.trim().is_empty()
        {
            return Err(invalid("审批观测的必要字段必须非空。"));
        }
        let expires_at_ms = parse_rfc3339_millis(&obs.expires_at)
            .ok_or_else(|| invalid("审批有效期必须是合法 RFC3339 时间戳。"))?;
        if passed(now_ms, expires_at_ms) {
            return Err(expired("审批请求已过有效期。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let run = store::run(&tx, &obs.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if run.state != RUN_ACCEPTED
            || run.route_ref != obs.route_id
            || run.generation != obs.generation
            || run.scope_id != obs.scope_id
        {
            return Err(target_mismatch(
                "审批必须绑定已受理且路由、代次、范围一致的尝试。",
            ));
        }
        let current = store::generation(&tx, &obs.route_id)
            .map_err(db_err)?
            .unwrap_or(run.generation);
        if current != obs.generation {
            return Err(stale("审批属于旧连接代次。"));
        }
        if let Some(existing) = store::approval_by_key(
            &tx,
            &obs.run_id,
            &obs.route_id,
            obs.generation,
            &obs.item_id,
            &obs.native_approval_id,
        )
        .map_err(db_err)?
        {
            tx.commit().map_err(db_err)?;
            return Ok(approval_to_public(&existing));
        }
        let row = store::ApprovalRow {
            id: store::next_id(&tx, "approval", "approval").map_err(db_err)?,
            run_id: obs.run_id.clone(),
            revision: 1,
            route_id: obs.route_id.clone(),
            generation: obs.generation,
            item_id: obs.item_id.clone(),
            native_approval_id: obs.native_approval_id.clone(),
            scope_id: obs.scope_id.clone(),
            expires_at: obs.expires_at.clone(),
            expires_at_ms,
            state: APPROVAL_PENDING.to_string(),
            decision: None,
        };
        store::approval_insert(&tx, &row).map_err(db_err)?;
        emit_approval_changed(&tx, now, &row.id, &row.run_id, APPROVAL_PENDING, 1)?;
        tx.commit().map_err(db_err)?;
        Ok(approval_to_public(&row))
    }

    /// Trusted seam: the native side resolved an approval before the user's
    /// answer arrived. Records the resolved key; replays never answer again.
    pub fn execution_resolve_approval_externally(
        &self,
        now: &str,
        approval_id: &str,
        decision: &str,
    ) -> Result<RunApproval, ApiError> {
        let _now_ms = parse_now(now)?;
        if decision != DECISION_ALLOW && decision != DECISION_DENY {
            return Err(invalid("decision 只能是 allow 或 deny。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let approval = store::approval(&tx, approval_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if approval.state == APPROVAL_RESOLVED || approval.state == APPROVAL_INVALID {
            tx.commit().map_err(db_err)?;
            return Ok(approval_to_public(&approval));
        }
        let new_revision = approval.revision + 1;
        store::approval_update(
            &tx,
            &approval.id,
            APPROVAL_RESOLVED,
            new_revision,
            Some(decision),
        )
        .map_err(db_err)?;
        emit_approval_changed(
            &tx,
            now,
            &approval.id,
            &approval.run_id,
            APPROVAL_RESOLVED,
            new_revision,
        )?;
        store::release_writer_if_idle(&tx, &approval.run_id).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        let updated = store::approval(&self.db, approval_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        Ok(approval_to_public(&updated))
    }

    /// AnswerRunApproval (approve/approve). One answer for the original
    /// approval; resolved, expired, withdrawn or old-generation answers are
    /// refused with zero external call and no state change.
    pub fn execution_answer_approval(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &AnswerRunApproval,
        port: &mut dyn ExecutionPort,
    ) -> Result<AnswerView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "approve")?;
        if req.decision != DECISION_ALLOW && req.decision != DECISION_DENY {
            return Err(invalid("decision 只能是 allow 或 deny。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let approval = store::approval(&tx, &req.approval_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let run = store::run(&tx, &approval.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !visible_run(caller, &run) || caller.actor_id != run.actor_id {
            return Err(hidden());
        }
        let grant = store::grant(&tx, &run.grant_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if grant.revoked {
            return Err(withdrawn("许可已撤回，不答复审批。"));
        }
        if passed(now_ms, grant.expires_at_ms) {
            return Err(expired("执行许可已过有效期，不答复审批。"));
        }
        let scope = store::scope(&tx, &run.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if passed(now_ms, scope.expires_at_ms) {
            return Err(expired("执行范围已过有效期，不答复审批。"));
        }
        let params = fingerprint(&serde_json::json!({
            "approvalId": req.approval_id,
            "expectedRevision": req.expected_revision,
            "decision": req.decision,
        }))?;
        match check_request(&tx, &req.request_id, "AnswerRunApproval", caller, &params)? {
            Dedup::Pending => return Err(uncertain("审批答复状态不明，保留 unknown，不重答。")),
            Dedup::Replay(outcome) => {
                if outcome == "pending" {
                    return Err(uncertain("审批答复状态不明，保留 unknown，不重答。"));
                }
                let id = replay_id(&outcome)?;
                let current = store::approval(&tx, &id)
                    .map_err(db_err)?
                    .ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(AnswerView {
                    approval: approval_to_public(&current),
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        if req.expected_revision != approval.revision {
            return Err(stale("预期修订与当前审批修订不符。"));
        }
        if approval.state != APPROVAL_PENDING {
            return Err(target_mismatch(
                "原审批已解决、失效或结果不明，拒绝再次答复。",
            ));
        }
        if passed(now_ms, approval.expires_at_ms) {
            return Err(expired("审批已过期，拒绝答复。"));
        }
        let generation = store::generation(&tx, &approval.route_id)
            .map_err(db_err)?
            .unwrap_or(run.generation);
        if approval.generation != run.generation
            || approval.route_id != run.route_ref
            || generation != approval.generation
        {
            return Err(target_mismatch(
                "审批属于旧连接或旧代次，禁止转给当前窗口。",
            ));
        }
        // Occupy the complete route and request before calling the port.
        let occupied_revision = approval.revision + 1;
        store::approval_update(&tx, &approval.id, APPROVAL_UNKNOWN, occupied_revision, None)
            .map_err(db_err)?;
        emit_approval_changed(
            &tx,
            now,
            &approval.id,
            &approval.run_id,
            APPROVAL_UNKNOWN,
            occupied_revision,
        )?;
        insert_request(
            &tx,
            &req.request_id,
            "AnswerRunApproval",
            caller,
            &params,
            "pending",
        )?;
        tx.commit().map_err(db_err)?;

        let ack = port.answer_approval(&ApprovalAnswerRequest {
            approval_id: approval.id.clone(),
            run_id: approval.run_id.clone(),
            route_id: approval.route_id.clone(),
            generation: approval.generation,
            item_id: approval.item_id.clone(),
            native_approval_id: approval.native_approval_id.clone(),
            decision: req.decision.clone(),
        });

        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let current = store::approval(&tx, &approval.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let next_revision = current.revision + 1;
        let view_state;
        match ack {
            AnswerAck::Resolved => {
                store::approval_update(
                    &tx,
                    &approval.id,
                    APPROVAL_RESOLVED,
                    next_revision,
                    Some(&req.decision),
                )
                .map_err(db_err)?;
                emit_approval_changed(
                    &tx,
                    now,
                    &approval.id,
                    &approval.run_id,
                    APPROVAL_RESOLVED,
                    next_revision,
                )?;
                store::request_finish(&tx, &req.request_id, &ok_outcome("approval", &approval.id))
                    .map_err(db_err)?;
                store::release_writer_if_idle(&tx, &approval.run_id).map_err(db_err)?;
                view_state = APPROVAL_RESOLVED.to_string();
            }
            AnswerAck::Unknown => {
                // Occupied unknown state stays; outcome recorded so a replay
                // reads the local state instead of answering again.
                store::request_finish(&tx, &req.request_id, &ok_outcome("approval", &approval.id))
                    .map_err(db_err)?;
                view_state = APPROVAL_UNKNOWN.to_string();
            }
            AnswerAck::Rejected => {
                store::approval_update(&tx, &approval.id, APPROVAL_INVALID, next_revision, None)
                    .map_err(db_err)?;
                emit_approval_changed(
                    &tx,
                    now,
                    &approval.id,
                    &approval.run_id,
                    APPROVAL_INVALID,
                    next_revision,
                )?;
                store::request_finish(&tx, &req.request_id, &ok_outcome("approval", &approval.id))
                    .map_err(db_err)?;
                store::release_writer_if_idle(&tx, &approval.run_id).map_err(db_err)?;
                view_state = APPROVAL_INVALID.to_string();
            }
        }
        tx.commit().map_err(db_err)?;
        let mut updated = store::approval(&self.db, &approval.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        updated.state = view_state;
        Ok(AnswerView {
            approval: approval_to_public(&updated),
            replayed: false,
        })
    }

    /// StopRun (dispatch/execute). Records the stop intent after registering
    /// the request, then sends at most once over the exact frozen route.
    pub fn execution_stop_run(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &StopRun,
        port: &mut dyn ExecutionPort,
    ) -> Result<StopView, ApiError> {
        let _ = parse_now(now)?;
        require_perm(caller, "execute")?;
        if req.request_id.trim().is_empty() {
            return Err(invalid("requestId 必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let run = store::run(&tx, &req.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        // execute action: only the original actor may stop; a manager may
        // read/write/revoke within the profile but never execute for others.
        if !visible_run(caller, &run) || caller.actor_id != run.actor_id {
            return Err(hidden());
        }
        let params = fingerprint(&serde_json::json!({
            "runId": req.run_id,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(&tx, &req.request_id, "StopRun", caller, &params)? {
            Dedup::Pending => return Err(uncertain("上次同标识停止状态不明。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let stop = store::stop(&tx, &id).map_err(db_err)?.ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(StopView {
                    stop: stop_to_public(&stop),
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        if req.expected_revision != run.revision {
            return Err(stale("预期修订与当前尝试修订不符。"));
        }
        if run.state != RUN_ACCEPTED {
            return Err(target_mismatch("只能定向停止已受理的在途尝试。"));
        }
        let generation = store::generation(&tx, &run.route_ref)
            .map_err(db_err)?
            .unwrap_or(run.generation);
        if generation != run.generation {
            return Err(target_mismatch("连接或实例代次已变化，不能定向停止。"));
        }
        if store::stop_for_run(&tx, &run.id).map_err(db_err)?.is_some() {
            return Err(target_mismatch("该尝试已登记停止，不重复发送。"));
        }
        let stop_id = store::next_id(&tx, "stop", "stop").map_err(db_err)?;
        let stop = store::StopRow {
            id: stop_id.clone(),
            run_id: run.id.clone(),
            route_id: run.route_ref.clone(),
            generation: run.generation,
            revision: 1,
            state: "requested".to_string(),
            effects_ref: None,
        };
        store::stop_insert(&tx, &stop).map_err(db_err)?;
        emit_stop_changed(&tx, now, &stop.id, &stop.run_id, "requested", 1)?;
        insert_request(
            &tx,
            &req.request_id,
            "StopRun",
            caller,
            &params,
            &ok_outcome("stop", &stop.id),
        )?;
        tx.commit().map_err(db_err)?;

        let ack = port.stop(&StopRequest {
            stop_id: stop.id.clone(),
            run_id: stop.run_id.clone(),
            route_id: stop.route_id.clone(),
            generation: stop.generation,
        });
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        match ack {
            StopAck::Confirmed { effects_ref } => {
                store::stop_update(&tx, &stop.id, "confirmed", 2, effects_ref.as_deref())
                    .map_err(db_err)?;
                emit_stop_changed(&tx, now, &stop.id, &stop.run_id, "confirmed", 2)?;
            }
            StopAck::Rejected => {
                store::stop_update(&tx, &stop.id, "rejected", 2, None).map_err(db_err)?;
                emit_stop_changed(&tx, now, &stop.id, &stop.run_id, "rejected", 2)?;
            }
            StopAck::Unknown => {
                store::stop_update(&tx, &stop.id, "unknown", 2, None).map_err(db_err)?;
                emit_stop_changed(&tx, now, &stop.id, &stop.run_id, "unknown", 2)?;
            }
        }
        tx.commit().map_err(db_err)?;
        let updated = store::stop(&self.db, &stop.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        Ok(StopView {
            stop: stop_to_public(&updated),
            replayed: false,
        })
    }

    /// ReconcileToolReturn (query/external_read). Uses only the dedicated
    /// side-effect-free return path; a Run receipt never substitutes for it.
    pub fn execution_reconcile_tool_return(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReconcileToolReturn,
        port: &mut dyn ReconcilePort,
    ) -> Result<ToolReturnReconcileView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "read")?;
        require_perm(caller, "external_read")?;
        if req.request_id.trim().is_empty() {
            return Err(invalid("requestId 必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let ret = store::tool_return(&tx, &req.return_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let waiting = store::run(&tx, &ret.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !visible_run(caller, &waiting) {
            return Err(hidden());
        }
        match store::read_grant_effective(
            &tx,
            &waiting.source_id,
            &waiting.account_id,
            &waiting.profile_id,
            now_ms,
        )
        .map_err(db_err)?
        {
            None => return Err(not_permitted("缺少独立的外部核对读权。")),
            Some(grant) if grant.revoked => {
                return Err(withdrawn("读权已撤回，停止核对并零查询。"));
            }
            Some(grant) if passed(now_ms, grant.expires_at_ms) => {
                return Err(expired("读权已过期，不延长权限。"));
            }
            Some(_) => {}
        }
        let grant = store::grant(&tx, &waiting.grant_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if grant.revoked {
            return Err(withdrawn("许可已撤回，停止核对并零查询。"));
        }
        let params = fingerprint(&serde_json::json!({
            "returnId": req.return_id,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(&tx, &req.request_id, "ReconcileToolReturn", caller, &params)? {
            Dedup::Pending => {
                return Err(uncertain(
                    "上次同标识交还核对中断，结果未知，禁止重复外调。",
                ))
            }
            Dedup::Replay(outcome) => {
                if outcome == "pending" {
                    return Err(uncertain(
                        "上次同标识交还核对中断，结果未知，禁止重复外调。",
                    ));
                }
                let id = replay_id(&outcome)?;
                let current = store::tool_return(&tx, &id)
                    .map_err(db_err)?
                    .ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(ToolReturnReconcileView {
                    tool_return: return_to_public(&current),
                    queried: false,
                    replayed: true,
                    reason: Some("重复核对标识只重读本地结果。".to_string()),
                });
            }
            Dedup::None => {}
        }
        if req.expected_revision != ret.revision {
            return Err(stale("预期修订与当前交还修订不符，零查询。"));
        }
        if ret.state != "unknown" {
            insert_request(
                &tx,
                &req.request_id,
                "ReconcileToolReturn",
                caller,
                &params,
                &ok_outcome("return", &ret.id),
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(ToolReturnReconcileView {
                tool_return: return_to_public(&ret),
                queried: false,
                replayed: false,
                reason: Some("交还已确认接收，不再核对。".to_string()),
            });
        }
        if pending_reconcile(&tx, "ReconcileToolReturn", "returnId", &ret.id)? {
            return Err(uncertain("该交还已有核对在途，合并或拒绝重复查询。"));
        }
        let generation = store::generation(&tx, &ret.route_id)
            .map_err(db_err)?
            .unwrap_or(ret.generation);
        let lookup = ReturnReconcileRequest {
            return_id: ret.id.clone(),
            run_id: ret.run_id.clone(),
            call_id: ret.call_id.clone(),
            review_run_id: ret.review_run_id.clone(),
            delivery_id: ret.delivery_id.clone(),
            version: ret.version.clone(),
            route_id: ret.route_id.clone(),
            generation: ret.generation,
            source_id: ret.source_id.clone(),
            account_id: ret.account_id.clone(),
            profile_id: ret.profile_id.clone(),
        };
        if generation != ret.generation || !port.supports_return(&lookup) {
            tx.commit().map_err(db_err)?;
            return Ok(ToolReturnReconcileView {
                tool_return: return_to_public(&ret),
                queried: false,
                replayed: false,
                reason: Some("缺少原通道归属或无副作用专用读路径，零查询。".to_string()),
            });
        }
        insert_request(
            &tx,
            &req.request_id,
            "ReconcileToolReturn",
            caller,
            &params,
            "pending",
        )?;
        tx.commit().map_err(db_err)?;

        let proof = port.lookup_return(&lookup);

        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let current = store::tool_return(&tx, &ret.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if let Some(proof) = proof {
            let expected = ReturnProof {
                source_id: current.source_id.clone(),
                account_id: current.account_id.clone(),
                profile_id: current.profile_id.clone(),
                route_id: current.route_id.clone(),
                generation: current.generation,
                run_id: current.run_id.clone(),
                call_id: current.call_id.clone(),
                review_run_id: current.review_run_id.clone(),
                delivery_id: current.delivery_id.clone(),
                version: current.version.clone(),
            };
            if proof == expected && current.state == "unknown" {
                store::tool_return_update(&tx, &current.id, "received", current.revision + 1)
                    .map_err(db_err)?;
                emit_return_changed(
                    &tx,
                    now,
                    &current.id,
                    &current.run_id,
                    "received",
                    current.revision + 1,
                )?;
            }
        }
        store::request_finish(&tx, &req.request_id, &ok_outcome("return", &ret.id))
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        let updated = store::tool_return(&self.db, &ret.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        Ok(ToolReturnReconcileView {
            tool_return: return_to_public(&updated),
            queried: true,
            replayed: false,
            reason: None,
        })
    }

    /// Trusted seam: record one waiting tool call owned by the waiting run.
    pub fn execution_record_waiting_call(
        &self,
        call_id: &str,
        run_id: &str,
        route_id: &str,
        generation: i64,
    ) -> Result<(), ApiError> {
        if call_id.trim().is_empty() || run_id.trim().is_empty() || route_id.trim().is_empty() {
            return Err(invalid("等待调用的标识必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let run = store::run(&tx, run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if run.state != RUN_ACCEPTED || run.route_ref != route_id || run.generation != generation {
            return Err(target_mismatch(
                "等待调用必须属于已受理且路由、代次一致的尝试。",
            ));
        }
        let current = store::generation(&tx, route_id)
            .map_err(db_err)?
            .unwrap_or(run.generation);
        if current != generation {
            return Err(stale("等待调用属于旧连接代次。"));
        }
        if let Some(existing) = store::waiting_call(&tx, call_id).map_err(db_err)? {
            if existing.run_id == run_id
                && existing.route_id == route_id
                && existing.generation == generation
            {
                tx.commit().map_err(db_err)?;
                return Ok(());
            }
            return Err(request_mismatch());
        }
        store::waiting_call_insert(
            &tx,
            &store::WaitingCallRow {
                call_id: call_id.to_string(),
                run_id: run_id.to_string(),
                route_id: route_id.to_string(),
                generation,
            },
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// ReturnToolResult (disclose/disclose). Occupies the unique return slot
    /// before the single external send; unknown remains unknown and no replay
    /// or new request can resend.
    pub fn execution_return_tool_result(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReturnToolResult,
        port: &mut dyn ExecutionPort,
    ) -> Result<ToolReturnView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "disclose")?;
        if req.request_id.trim().is_empty() {
            return Err(invalid("requestId 必须非空。"));
        }
        for (label, value) in [
            ("runId", &req.run_id),
            ("callId", &req.call_id),
            ("reviewRunId", &req.review_run_id),
            ("deliveryId", &req.delivery_id),
            ("version", &req.version),
        ] {
            if value.trim().is_empty() {
                return Err(invalid(format!("{label} 必须非空。")));
            }
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let waiting = store::run(&tx, &req.run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        // disclose action: only the original actor may disclose; a manager
        // cannot act for another principal.
        if !visible_run(caller, &waiting) || caller.actor_id != waiting.actor_id {
            return Err(hidden());
        }
        // Precise disclose permit bound to the reviewed result, version and
        // the waiting run's trusted subject (source/account/profile/actor).
        match store::disclose_grant(
            &tx,
            &waiting.source_id,
            &waiting.account_id,
            &waiting.profile_id,
            &waiting.actor_id,
            &req.review_run_id,
            &req.version,
        )
        .map_err(db_err)?
        {
            None => return Err(not_permitted("缺少绑定该复核结果、版本与主体的披露许可。")),
            Some(grant) if grant.revoked => {
                return Err(withdrawn("披露许可已撤回，不交还结果。"));
            }
            Some(grant) if passed(now_ms, grant.expires_at_ms) => {
                return Err(expired("披露许可已过期，不恢复旧批准。"));
            }
            Some(_) => {}
        }
        let params = fingerprint(&serde_json::json!({
            "runId": req.run_id,
            "callId": req.call_id,
            "reviewRunId": req.review_run_id,
            "deliveryId": req.delivery_id,
            "version": req.version,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(&tx, &req.request_id, "ReturnToolResult", caller, &params)? {
            Dedup::Pending => return Err(uncertain("上次同标识交还状态不明。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let ret = store::tool_return(&tx, &id)
                    .map_err(db_err)?
                    .ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(ToolReturnView {
                    tool_return: return_to_public(&ret),
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        if req.expected_revision != waiting.revision {
            return Err(stale("预期修订与当前等待尝试修订不符。"));
        }
        if waiting.state != RUN_ACCEPTED {
            return Err(target_mismatch("原等待尝试已结束或无等待通道，不交还。"));
        }
        let Some(waiting_call) = store::waiting_call(&tx, &req.call_id).map_err(db_err)? else {
            return Err(target_mismatch("未找到属于该等待尝试的原工具调用。"));
        };
        if waiting_call.run_id != waiting.id
            || waiting_call.route_id != waiting.route_ref
            || waiting_call.generation != waiting.generation
        {
            return Err(target_mismatch("等待调用归属或路由不一致。"));
        }
        let generation = store::generation(&tx, &waiting.route_ref)
            .map_err(db_err)?
            .unwrap_or(waiting.generation);
        if generation != waiting.generation {
            return Err(target_mismatch("连接代次已变化，不能向旧通道交还。"));
        }
        let Some(review) = store::run(&tx, &req.review_run_id).map_err(db_err)? else {
            return Err(target_mismatch("复核尝试不存在或已失效。"));
        };
        if !visible_run(caller, &review)
            || review.state != RUN_SUCCEEDED
            || review.target_version != req.version
            || review.parent_run_id.as_deref() != Some(waiting.id.as_str())
        {
            return Err(target_mismatch(
                "复核未完成、版本不符或与等待尝试无直接关联。",
            ));
        }
        if store::tool_return_by_call(&tx, &req.call_id)
            .map_err(db_err)?
            .is_some()
        {
            return Err(target_mismatch("该调用交还位已占用，不重复发送。"));
        }
        let return_id = store::next_id(&tx, "return", "return").map_err(db_err)?;
        let row = store::ToolReturnRow {
            id: return_id.clone(),
            run_id: waiting.id.clone(),
            call_id: req.call_id.clone(),
            review_run_id: req.review_run_id.clone(),
            delivery_id: req.delivery_id.clone(),
            version: req.version.clone(),
            route_id: waiting.route_ref.clone(),
            generation: waiting.generation,
            revision: 1,
            state: "unknown".to_string(),
            source_id: waiting.source_id.clone(),
            account_id: waiting.account_id.clone(),
            profile_id: waiting.profile_id.clone(),
        };
        store::tool_return_insert(&tx, &row).map_err(db_err)?;
        emit_return_changed(&tx, now, &row.id, &row.run_id, "unknown", 1)?;
        insert_request(
            &tx,
            &req.request_id,
            "ReturnToolResult",
            caller,
            &params,
            &ok_outcome("return", &row.id),
        )?;
        tx.commit().map_err(db_err)?;

        let ack = port.return_result(&ToolReturnRequest {
            return_id: row.id.clone(),
            run_id: row.run_id.clone(),
            call_id: row.call_id.clone(),
            review_run_id: row.review_run_id.clone(),
            delivery_id: row.delivery_id.clone(),
            version: row.version.clone(),
            route_id: row.route_id.clone(),
            generation: row.generation,
            source_id: row.source_id.clone(),
            account_id: row.account_id.clone(),
            profile_id: row.profile_id.clone(),
        });
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if let ReturnAck::Received(proof) = ack {
            // Re-read inside the transaction: if another path already moved
            // the return to received, never emit a duplicate state event.
            if let Some(current) = store::tool_return(&tx, &row.id).map_err(db_err)? {
                let expected = ReturnProof {
                    source_id: current.source_id.clone(),
                    account_id: current.account_id.clone(),
                    profile_id: current.profile_id.clone(),
                    route_id: current.route_id.clone(),
                    generation: current.generation,
                    run_id: current.run_id.clone(),
                    call_id: current.call_id.clone(),
                    review_run_id: current.review_run_id.clone(),
                    delivery_id: current.delivery_id.clone(),
                    version: current.version.clone(),
                };
                if proof == expected && current.state == "unknown" {
                    let next_revision = current.revision + 1;
                    store::tool_return_update(&tx, &current.id, "received", next_revision)
                        .map_err(db_err)?;
                    emit_return_changed(
                        &tx,
                        now,
                        &current.id,
                        &current.run_id,
                        "received",
                        next_revision,
                    )?;
                }
            }
        }
        tx.commit().map_err(db_err)?;
        let updated = store::tool_return(&self.db, &row.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        Ok(ToolReturnView {
            tool_return: return_to_public(&updated),
            replayed: false,
        })
    }

    /// Receipts recorded for one run, in accounting order.
    pub fn execution_receipts(&self, run_id: &str) -> Result<Vec<Receipt>, ApiError> {
        store::ensure(&self.db).map_err(db_err)?;
        Ok(store::receipts_for_run(&self.db, run_id)
            .map_err(db_err)?
            .iter()
            .map(receipt_to_public)
            .collect())
    }

    /// Domain events in emission order. #73 consumes them by eventId dedup.
    pub fn execution_events(&self) -> Result<Vec<ExecutionEvent>, ApiError> {
        store::ensure(&self.db).map_err(db_err)?;
        let mut out = Vec::new();
        for row in store::events(&self.db).map_err(db_err)? {
            let event = match row.kind.as_str() {
                "RunChanged" => ExecutionEvent::RunChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "ReceiptRecorded" => ExecutionEvent::ReceiptRecorded(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "ExecutionGrantChanged" => ExecutionEvent::ExecutionGrantChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "RunApprovalChanged" => ExecutionEvent::RunApprovalChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "RunStopChanged" => ExecutionEvent::RunStopChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "ToolReturnChanged" => ExecutionEvent::ToolReturnChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                other => return Err(invalid(format!("未知事件类别 {other}。"))),
            };
            out.push(event);
        }
        Ok(out)
    }
}
