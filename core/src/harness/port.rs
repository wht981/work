//! Narrow read-only port to a harness adapter (#16) and instance pool (#26).
//! The core calls this port only for `external_read` operations after the
//! read grant, dedup registry and scope checks pass. The port never starts
//! processes, resumes threads or mutates native state; an implementation
//! that cannot prove a probe is side-effect free must not be installed.
use serde::{Deserialize, Serialize};

/// Frozen identity of a native thread: trusted source, account, profile and
/// the native thread handle. Chat, display names, processes, connections,
/// paths and re-registrable aliases never take part in this key.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct NativeKey {
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub native_thread: String,
}

impl NativeKey {
    pub fn encode(&self) -> String {
        serde_json::json!([
            self.source_id,
            self.account_id,
            self.profile_id,
            self.native_thread
        ])
        .to_string()
    }
}

/// One catalog page read for the frozen scope of one selection.
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogRequest {
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    /// Frozen scope identity the answer must echo; drifted answers are dropped.
    pub scope_key: String,
    /// Connection/instance generation the answer must belong to.
    pub generation: i64,
    pub selection: i64,
}

/// A single catalog page as observed from the harness.
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogPage {
    pub scope_key: String,
    pub generation: i64,
    /// Source-side revision of the catalog for this applicability scope.
    pub revision: i64,
    pub complete: bool,
    /// Why the page is incomplete, when it is.
    pub missing: Option<String>,
    pub model_ids: Vec<String>,
    pub actions: Vec<String>,
    /// Reference to source, version, observation basis and limits.
    pub evidence_id: String,
    pub observed_at: String,
    pub expires_at: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InspectRequest {
    pub key: NativeKey,
    pub generation: i64,
}

/// A verified observation of a native session. `history` holds only
/// references inside the permitted range, never content.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeObservation {
    pub native_thread: String,
    pub reachable: bool,
    pub history: Vec<String>,
    pub verified_at: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubscribeRequest {
    pub key: NativeKey,
    pub until: String,
    pub generation: i64,
}

/// Read-only probes against one harness. Every method is allowed to return
/// `None` when the environment is offline or unreachable; the core then
/// keeps the previous locally recorded facts viewable with their timestamps.
pub trait HarnessPort {
    /// Read one catalog page. Must not negotiate execution capabilities.
    fn read_catalog(&mut self, request: &CatalogRequest) -> Option<CatalogPage>;
    /// Observe a native session without waking, resuming or modifying it.
    fn inspect(&mut self, request: &InspectRequest) -> Option<NativeObservation>;
    /// Subscribe to later changes of one permitted thread. Must not wake,
    /// resume or modify the thread and must be limitable to the given scope.
    fn subscribe(&mut self, request: &SubscribeRequest) -> Option<String>;
    /// Release observation resources for one subscription handle.
    fn unsubscribe(&mut self, handle: &str);
}
