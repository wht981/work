//! P8. Only Core writes. Observe committed rows through a separate read-only
//! connection, and actual boundary calls through per-test in-memory ports.
//!
//! The common baseline predates P7. In an isolated copy containing P7 and P8,
//! run the additional four tests against P7's actual chooser (no stub). For
//! the registered facade use the following commands in that copy only:
//!
//!     echo 'use records::compose::context::project as p7;' >> core/tests/project_journey.rs
//!     echo '#[path="project_journey/combined.rs"] mod combined;' >> core/tests/project_journey.rs
//!     sh app/cargo.sh test --offline --locked -p records --test project_journey combined_p7
//!
//! Until the integration owner registers context, replace only the first echo
//! with the two lines below. This checks module behavior, not registration.
//!
//!     echo 'pub use records::{chat,compose,events,materials,Core};' >> core/tests/project_journey.rs
//!     echo '#[path="../src/compose/context/project.rs"] mod p7;' >> core/tests/project_journey.rs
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
