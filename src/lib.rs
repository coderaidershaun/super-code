//! Provides the library behind the `super-code` binary, each command and its
//! error, to support the binary and its tests so that both reach the same code.

pub mod commands;
pub mod config;
pub mod error;
pub mod halt;
pub mod packets;
mod process;
pub mod skills;
pub mod store;
pub mod vendors;
