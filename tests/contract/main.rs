//! Provides the contract tests: each seam where super-code meets something it does
//! not own — a vendor's CLI and stream, the run store, the config files, the lines an
//! agent reads — to support changes inside super-code so that a seam that moves
//! fails here, named, before an agent or a person meets it.

mod agent_lines;
mod backends;
mod configs;
mod decision;
mod notes;
mod store;
#[allow(dead_code)]
#[path = "../support/mod.rs"]
mod support;
mod vendor_failures;
mod vendor_others;
mod vendors;
