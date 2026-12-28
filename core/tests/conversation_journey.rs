//! V7 uses the public Core facade. Only the test ports observe external effects.
//! No shared runtime fixture, client, clock, or production database.
#[path = "conversation_journey/baseline.rs"]
mod baseline;
#[path = "conversation_journey/controls.rs"]
mod controls;
#[path = "conversation_journey/fixture.rs"]
mod fixture;
#[path = "conversation_journey/history.rs"]
mod history;
#[path = "conversation_journey/ports.rs"]
mod ports;
#[path = "conversation_journey/recovery.rs"]
mod recovery;
#[path = "conversation_journey/sending.rs"]
mod sending;
#[path = "conversation_journey/switching.rs"]
mod switching;
