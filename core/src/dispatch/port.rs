//! Narrow ports to the execution adapter (#16), instance pool (#26) and
//! side-effect-free reconciliation paths. The core owns every authorization
//! and persistence decision; a port implementation only performs the exact
//! external step it is handed. Tests use pure mocks and synthetic data; no
//! real account, model or subprocess is ever touched by this module.
use serde::{Deserialize, Serialize};

/// Frozen identity of the instance/connection the core acquired for one
/// send. Release of a lease never implies release of the logical write lock.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Lease {
    pub id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub route_id: String,
    pub generation: i64,
}

impl Lease {
    pub(super) fn matches(&self, request: &AcquireRequest) -> bool {
        !self.id.trim().is_empty()
            && self.source_id == request.source_id
            && self.account_id == request.account_id
            && self.profile_id == request.profile_id
            && self.route_id == request.route_ref
            && self.generation == request.generation
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AcquireRequest {
    pub run_id: String,
    pub scope_id: String,
    pub grant_id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub route_ref: String,
    pub generation: i64,
    pub target_id: String,
    pub target_version: String,
    pub content_ref: String,
    pub capability_revision: i64,
    pub limits_ref: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StartRequest {
    pub run_id: String,
    pub route_ref: String,
    pub generation: i64,
    pub amount: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SendRequest {
    pub run_id: String,
    pub route_ref: String,
    pub generation: i64,
    pub target_id: String,
    pub target_version: String,
    pub content_ref: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StartAck {
    Started,
    /// Trusted proof that nothing was started or sent (zero-send evidence).
    ZeroSend(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SendAck {
    /// The attempt may have left the process and no receipt was obtained.
    Unknown,
    /// A trusted adapter observation arrived after the single send.
    Observed(ReceiptObservation),
    /// Trusted zero-send evidence obtained before transmission.
    ZeroSend(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalAnswerRequest {
    pub approval_id: String,
    pub run_id: String,
    pub route_id: String,
    pub generation: i64,
    pub item_id: String,
    pub native_approval_id: String,
    pub decision: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AnswerAck {
    Resolved,
    /// The answer was sent but its outcome is unknown. Never answer twice.
    Unknown,
    /// The route refused the answer; the approval stays unresolved.
    Rejected,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StopRequest {
    pub stop_id: String,
    pub run_id: String,
    pub route_id: String,
    pub generation: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StopAck {
    Confirmed { effects_ref: Option<String> },
    Rejected,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolReturnRequest {
    pub return_id: String,
    pub run_id: String,
    pub call_id: String,
    pub review_run_id: String,
    pub delivery_id: String,
    pub version: String,
    pub route_id: String,
    pub generation: i64,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
}

/// Complete receipt proof for one tool return. Every field must match the
/// frozen return tuple before the local state can become `received`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReturnProof {
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub route_id: String,
    pub generation: i64,
    pub run_id: String,
    pub call_id: String,
    pub review_run_id: String,
    pub delivery_id: String,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReturnAck {
    Received(ReturnProof),
    Unknown,
    Rejected,
}

/// One immutable receipt observation reported by a trusted adapter or the
/// send path. Fields mirror the frozen identity so a late, wrong-generation
/// or wrong-version proof can be isolated without touching local state.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReceiptObservation {
    pub run_id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub route_id: String,
    pub generation: i64,
    pub native_object_id: String,
    pub native_run_id: Option<String>,
    pub event_id: String,
    pub target_version: String,
    /// One of: not_sent, accepted, progress, succeeded, failed, interrupted.
    pub kind: String,
    pub evidence_id: String,
    pub observed_at: String,
    /// Optional observed run revision. An older revision never moves state.
    pub run_revision: Option<i64>,
}

impl ReceiptObservation {
    // A directed reply must match its request before the shared receipt validator
    // checks the reported run. Independent observations have no request owner.
    pub(super) fn matches_run_id(&self, expected: &str) -> bool {
        self.run_id == expected
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReconcileRequest {
    pub run_id: String,
    pub scope_id: String,
    pub grant_id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub route_ref: String,
    pub generation: i64,
    pub target_id: String,
    pub target_version: String,
    pub content_ref: String,
    pub origin_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReturnReconcileRequest {
    pub return_id: String,
    pub run_id: String,
    pub call_id: String,
    pub review_run_id: String,
    pub delivery_id: String,
    pub version: String,
    pub route_id: String,
    pub generation: i64,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
}

/// External execution port. Every method is called at most once per
/// registered action; the core never retries a send, answer, stop or return.
pub trait ExecutionPort {
    /// Acquire one instance lease. `None` is trusted zero-send evidence.
    fn acquire(&mut self, request: &AcquireRequest) -> Option<Lease>;
    /// Start the registered action on the acquired lease.
    fn start(&mut self, lease: &Lease, request: &StartRequest) -> StartAck;
    /// Send exactly once. After this call an ambiguous result stays unknown.
    fn send(&mut self, lease: &Lease, request: &SendRequest) -> SendAck;
    /// Called once after handling this send (including receipt commit or
    /// rollback), also on unwind. Must not panic or imply a Run terminal state.
    fn release(&mut self, lease: &Lease);
    fn answer_approval(&mut self, request: &ApprovalAnswerRequest) -> AnswerAck;
    fn stop(&mut self, request: &StopRequest) -> StopAck;
    fn return_result(&mut self, request: &ToolReturnRequest) -> ReturnAck;
}

/// Narrow read-only reconciliation port. `supports_*` must be pure and is
/// queried before registration, so an unavailable side-effect-free path
/// produces zero external lookups. `lookup*` is called at most once per
/// registered operation identifier Q.
pub trait ReconcilePort {
    fn supports_reconcile(&self, request: &ReconcileRequest) -> bool;
    fn lookup(&mut self, request: &ReconcileRequest) -> Option<ReceiptObservation>;
    fn supports_return(&self, request: &ReturnReconcileRequest) -> bool;
    /// Dedicated read-only path for tool returns; a Run receipt can never
    /// stand in for it.
    fn lookup_return(&mut self, request: &ReturnReconcileRequest) -> Option<ReturnProof>;
}
