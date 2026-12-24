//! Provides `super-code codebase`, to support repository navigation
//! so that a new agent can see the code layout in one call.

pub mod agents_md;
mod language;
mod module_comment;
mod opening;
mod smells;
mod tree;
mod walk;

pub use opening::{MAX_OPENING_LINES, opening_fault};
pub use smells::{SmellsOptions, run as smells};
pub use tree::{CodebaseOptions, run};
