//! C1: real harness bindings, SQLite writer arbitration and ProcessPool.
//! Reuse only test setup and recording ports from the earlier journeys.
#[path = "conversation_journey/baseline.rs"]
pub mod baseline;
#[path = "continuity_journey/environment.rs"]
pub mod environment;
#[path = "conversation_journey/fixture.rs"]
pub mod fixture;
#[path = "wave_c1/load.rs"]
mod load;
#[path = "conversation_journey/ports.rs"]
pub mod ports;
#[path = "wave_c1/service.rs"]
mod service;

// Keep the suite within its largest requested load even under parallel libtest.
static LOAD: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn wave_c1_normal() {
    let _load = LOAD.lock().unwrap_or_else(|e| e.into_inner());
    for width in [1, 8, 32] {
        load::exercise(width, load::Case::Shared);
    }
    if std::env::var("WORK_C1_MANUAL").as_deref() == Ok("100") && std::env::var_os("CI").is_none() {
        load::exercise(100, load::Case::Shared);
    }
}

#[test]
fn wave_c1_reject() {
    let _load = LOAD.lock().unwrap_or_else(|e| e.into_inner());
    load::exercise(8, load::Case::Budget);
    load::exercise(8, load::Case::Exclusive);
    load::exercise(8, load::Case::Contended);
}
