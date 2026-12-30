//! Exercise project handoff through the same public facade available to the host.
use records::compose::context::project;

#[path = "project_context/cases.rs"]
mod cases;
#[path = "project_context/fixture.rs"]
mod fixture;
#[path = "project_context/registered.rs"]
mod registered;
