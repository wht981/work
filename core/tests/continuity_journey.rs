//! W8 exercises the public APIs on a fresh database per scenario. Share only
//! the previous journey's test setup and recording ports, never its test cases.
#[path = "conversation_journey/baseline.rs"]
pub mod baseline;
#[path = "conversation_journey/fixture.rs"]
pub mod fixture;
#[path = "conversation_journey/ports.rs"]
pub mod ports;

#[path = "continuity_journey/retry.rs"]
mod retry;
