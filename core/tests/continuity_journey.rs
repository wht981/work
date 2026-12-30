//! W8 exercises the public APIs on a fresh database per scenario. Share only
//! the previous journey's test setup and recording ports, never its test cases.
//! The planning SHA has no W2 chooser, W3 page/permission types or W4 notification.
//! Run their additional public-API probes in an isolated export of a reviewed SHA:
//! python3 -EsB core/tests/continuity_journey/candidate.py W2 FULL_SHA
//! Use W3 or W4 for their respective inputs and W8 for an existing combined commit.
#[path = "conversation_journey/baseline.rs"]
pub mod baseline;
#[path = "conversation_journey/fixture.rs"]
pub mod fixture;
#[path = "conversation_journey/ports.rs"]
pub mod ports;

#[path = "continuity_journey/retry.rs"]
mod retry;

#[path = "continuity_journey/codex.rs"]
mod codex;
#[path = "continuity_journey/drafts.rs"]
mod drafts;
#[path = "continuity_journey/environment.rs"]
mod environment;
#[path = "continuity_journey/preview.rs"]
mod preview;
#[path = "continuity_journey/service.rs"]
mod service;
#[path = "continuity_journey/subscription.rs"]
mod subscription;
#[path = "continuity_journey/windows.rs"]
mod windows;
#[path = "continuity_journey/writer.rs"]
mod writer;
