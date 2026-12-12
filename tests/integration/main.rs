//! Provides the integration tests: whole scenarios run through the `super-code`
//! binary against fake vendors and real git — a run's life, the way into a job, a
//! job from packets to its merged result, the clean pipeline and the codebase map —
//! to support changes anywhere in super-code so that a flow a person or agent relies
//! on fails here, at the step that broke.

mod apply;
mod base;
mod check;
mod clean;
mod codebase;
mod database;
mod delegation;
mod delivery;
mod entry;
mod languages;
mod messages;
mod openings;
mod packets;
mod policy;
mod runs;
mod setup;
mod smells;
#[allow(dead_code)]
#[path = "../support/mod.rs"]
mod support;
mod tokens;
mod trees;
mod walkthrough;
mod watch;
