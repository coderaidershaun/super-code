//! Provides entry points for CLI commands, to support independent changes so that each command
//! keeps its own implementation.

pub mod check;
pub mod codebase;
mod console;
pub mod decision;
mod fit;
mod history;
mod intake;
pub mod packets;
mod project;
pub mod run;
pub mod tree;
pub mod watch;

use console::{fields, links, stdout, store_options};
pub use history::{halt, messages, recovery, show};
pub use intake::{master, orchestrators, start};
use project::{chosen, orchestration, profile};
pub use project::{config, init, vendors};
