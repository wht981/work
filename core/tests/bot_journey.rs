//! #252. Reuse only the public chat setup, scratch database and recording ports.
//! No execution, source or account outside this test process.
#[path = "conversation_journey/baseline.rs"]
pub mod baseline;
#[path = "conversation_journey/fixture.rs"]
pub mod fixture;
#[path = "conversation_journey/ports.rs"]
pub mod ports;

#[path = "bot_journey/availability.rs"]
mod availability;
#[path = "bot_journey/copy.rs"]
mod copy;
#[path = "bot_journey/delivery.rs"]
mod delivery;
#[path = "bot_journey/environment.rs"]
mod environment;
#[path = "bot_journey/identity.rs"]
mod identity;
#[path = "bot_journey/memory.rs"]
mod memory;
#[path = "bot_journey/pending.rs"]
mod pending;
#[path = "bot_journey/replies.rs"]
mod replies;
#[path = "bot_journey/support.rs"]
mod support;
