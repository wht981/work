//! P8. Only Core writes. Observe committed rows through a separate read-only
//! connection, and actual boundary calls through per-test in-memory ports.
//!
//! C07 and the same-name revocation case exercise the public project chooser.
//! Run check.sh to focus on the chooser, or check.sh --bot to include Chat's
//! pinned selection. Both use this same integration test binary.
#[path = "project_journey/combined.rs"]
mod combined_p7;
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
