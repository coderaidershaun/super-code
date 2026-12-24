//! Provides CLI scenarios using Git and fake vendors, to support workflow changes so that tests
//! catch failures at the step a person would run.

mod apply;
mod base;
mod blocks;
mod check;
mod clean;
mod codebase;
mod database;
mod delegation;
mod delivery;
mod downtime;
mod entry;
mod languages;
mod mail;
mod master;
mod messages;
mod openings;
mod packets;
mod policy;
mod recovery;
mod revisions;
mod runs;
mod setup;
mod smells;
mod stop;
#[allow(dead_code)]
#[path = "../support/mod.rs"]
mod support;
mod tokens;
mod trees;
mod validation;
mod walkthrough;
mod watch;
