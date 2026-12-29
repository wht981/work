//! Codex native protocol adapter. Owns connection semantics only: framing,
//! handshake and capabilities, read-only history, restricted turn start,
//! approval routing, targeted interrupt and reconnect reconciliation. It
//! never spawns processes (#26 owns handles via the injected transport) and
//! never touches a database. All evidence in this crate is simulated; real
//! binaries and real accounts are untested.
//!
//! Trust boundary: the trusted core runs in the same process and owns every
//! `&mut Session`/`&mut Gate`; permit issuance is the core's in-process
//! signing right, and the gate's issuance ledger is the whole trust root.
//! Any permit id the gate never registered is refused fail-closed. No
//! cryptographic signing is involved and none is claimed.
mod gate;
mod json;
mod native;
mod proto;
mod session;
mod transport;
mod wire;

pub use gate::{Gate, GateError, Permit, Scope};
pub use json::Value;
pub use native::{HistoryPage, NativeSession};
pub use proto::{
    answer_approval, approval_route, interrupt, is_execution, is_read_only, read_history,
    start_turn, status, Capabilities, Evidence, ExecutionPayload, Message, INITIALIZE,
    ITEM_APPROVAL, REQUEST_STATUS, THREAD_READ, THREAD_RESUME, TURN_INTERRUPT, TURN_START,
};
pub use session::{Notice, RejectReason, Session, SessionError};
pub use transport::{Event, Scripted, Transport};
pub use wire::{Approvals, Wire};

/// What the pool (#26) must satisfy to launch an instance this adapter can
/// talk to. The core passes these conditions with the instance request; the
/// adapter does not check them itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchRequirements {
    pub vendor: &'static str,
    pub command: &'static str,
    pub args: &'static [&'static str],
    /// Wire framing of the injected transport handle.
    pub framing: &'static str,
    /// Minimum protocol version the handshake negotiates.
    pub min_protocol: i64,
}

pub fn launch_requirements() -> LaunchRequirements {
    LaunchRequirements {
        vendor: "codex",
        command: "codex",
        args: &["app-server"],
        framing: "ndjson",
        min_protocol: 1,
    }
}

/// Whether a pool configuration can host this adapter. Compatibility is a
/// launch-time condition only; it grants no permission.
pub fn compatible(config: &handoff::Config) -> bool {
    !config.account.trim().is_empty()
        && !config.profile.trim().is_empty()
        && !config.launch.trim().is_empty()
}

#[test]
fn launch_conditions_are_declared_for_the_pool() {
    let requirements = launch_requirements();
    assert_eq!(requirements.vendor, "codex");
    assert_eq!(requirements.framing, "ndjson");
    assert!(compatible(&handoff::Config {
        account: "a".into(),
        profile: "p".into(),
        launch: "fixture-v1".into(),
    }));
    assert!(!compatible(&handoff::Config {
        account: " ".into(),
        profile: "p".into(),
        launch: "fixture-v1".into(),
    }));
}
