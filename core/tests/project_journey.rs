//! P8. Only Core writes. Observe committed rows through a separate read-only
//! connection, and actual boundary calls through per-test in-memory ports.
//!
//! Run `sh core/tests/project_journey/check.sh` in a trusted, committed
//! combination to test the registered P7 chooser. Add --bot when the tree
//! includes B1 and Bot selection, to exercise the actual Chat target as well.
//! On the older baseline, supply the reviewed P7 full SHA to exercise its
//! module in an isolated copy.
//! Module checks alone cannot establish that the facade is registered.
#[path = "project_journey/disclosure.rs"]
mod disclosure;
#[path = "project_journey/fixture.rs"]
mod fixture;
#[path = "project_journey/journey.rs"]
mod journey;
#[path = "project_journey/materials.rs"]
mod material_cases;
#[path = "project_journey/projects.rs"]
mod projects;
