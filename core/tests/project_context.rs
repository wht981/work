//! P7. The shared compose root still needs registration by its owner.
//! Use the production module unchanged against the public records facade.
pub use records::{chat, compose, events, materials, Core};
#[path = "project_context/fixture.rs"]
mod fixture;
#[path = "../src/compose/context/project.rs"]
mod project;

#[path = "project_context/cases.rs"]
mod cases;
