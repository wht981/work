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
//! process, reads a real account or calls a model.
mod access;
mod approval;
mod authority;
mod events;
mod grants;
mod port;
mod read_grant;
mod receipt;
mod reconcile;
mod request;
mod runs;
mod scope;
mod send;
mod stop;
mod store;
mod submit;
#[cfg(test)]
mod tests;
mod time;
mod tool_lookup;
mod tool_return;
mod writer;

use handoff::api::execution::{
    ExecutionGrant, ExecutionGrantChanged, ExecutionScope, Receipt, ReceiptRecorded, Run,
    RunApproval, RunApprovalChanged, RunChanged, RunStop, RunStopChanged, SubmitRun, ToolReturn,
    ToolReturnChanged,
};
use handoff::api::ApiError;
use serde::{Deserialize, Serialize};

pub use port::{
    AcquireRequest, AnswerAck, ApprovalAnswerRequest, ExecutionPort, Lease, ReceiptObservation,
    ReconcilePort, ReconcileRequest, ReturnAck, ReturnProof, ReturnReconcileRequest, SendAck,
    SendRequest, StartAck, StartRequest, StopAck, StopRequest, ToolReturnRequest,
};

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

impl<P, W> crate::Core<P, W> {
    /// SubmitRun (dispatch/execute). Persist grant spend, writer lock, request
    /// ledger and run (unknown) in one transaction before any external call.
    pub fn execution_submit_run(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        port: &mut dyn ExecutionPort,
    ) -> Result<SubmitView, ApiError> {
        self.submit_run(caller, now, req, port, None)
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
        self.submit_run(caller, now, req, port, Some(meta))
    }

    fn submit_run(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        port: &mut dyn ExecutionPort,
        chat: Option<&ChatRunLinkMeta<'_>>,
    ) -> Result<SubmitView, ApiError> {
        match self.register_attempt(caller, now, req, chat)? {
            submit::Submission::Replay(view) => Ok(view),
            submit::Submission::Registered { now_ms, acquire } => {
                self.send_registered(now, now_ms, acquire, port)
            }
        }
    }
}
