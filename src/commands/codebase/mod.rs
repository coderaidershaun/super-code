//! Provides `super-code codebase`, which reads the source files of the working
//! directory, to support an agent new to a repository so that it finds its way
//! around in one call.

mod language;
mod module_comment;
mod tree;
mod walk;

pub use tree::{CodebaseOptions, run};
