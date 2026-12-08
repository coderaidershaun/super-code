//! Provides `super-code codebase`, which reads the source files of the working
//! directory, to support an agent new to a repository so that it finds its way
//! around in one call.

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
