//! `super-code codebase`: reads the source files of the working directory, so
//! an agent finds its way around a repo in one call.

mod language;
mod module_comment;
mod tree;
mod walk;

pub use tree::{CodebaseOptions, run};
