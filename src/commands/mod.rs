//! Provides one module per `super-code` command, plus the helpers they share, to
//! support a command line where each command is found by its name so that a
//! change to one command stays in its own module.

pub mod check;
pub mod codebase;
pub mod config;
pub mod decision;
mod fields;
mod fit;
pub mod follow;
pub mod halt;
pub mod init;
pub mod install;
mod links;
mod orchestration;
pub mod orchestrators;
pub mod packets;
pub mod prompt;
pub mod run;
pub mod runs;
pub mod show;
pub mod start;
mod stdout;
mod store_options;
pub mod tree;
pub mod vendors;
pub mod watch;
