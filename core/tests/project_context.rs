//! P7. The shared compose root still needs registration by its owner.
//! On the pre-P6 baseline inject a synthetic binding port. An inherent method
//! on Core takes precedence once P6 lands. check.sh also compiles an isolated
//! consumer of the registered public API with no synthetic binding port.
pub use records::{chat, compose, events, materials, Core};
#[path = "project_context/baseline.rs"]
mod baseline;
#[path = "project_context/fixture.rs"]
mod fixture;
pub mod project {
    pub use super::baseline::BaselineDisclosure;
    include!("../src/compose/context/project.rs");
}

#[path = "project_context/cases.rs"]
mod cases;
