//! H8. Only reuse public fixture setup and recording ports, never sibling tests.
#[path = "conversation_journey/baseline.rs"]
pub mod baseline;
#[path = "harness_journey/catalog.rs"]
mod catalog;
#[path = "continuity_journey/environment.rs"]
pub mod environment;
#[path = "conversation_journey/fixture.rs"]
pub mod fixture;
#[path = "conversation_journey/ports.rs"]
pub mod ports;
#[path = "harness_journey/switch.rs"]
mod switch;
#[path = "harness_journey/windows.rs"]
mod windows;
