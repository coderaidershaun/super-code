//! Provides CLI contracts, to support automation so that changes to shared formats fail here.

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
mod vendors;
