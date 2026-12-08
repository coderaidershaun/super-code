//! Integration tests of `super-code run` and the commands that read its record,
//! one child module for each concern. Each one runs the built `super-code` binary
//! against a fake vendor CLI that replays a recorded stream, so no test needs a
//! real vendor or the network.

mod apply;
mod base;
mod check;
mod clean;
mod configs;
mod database;
mod decide;
mod discover;
mod entry;
mod fit;
mod halt;
mod live;
mod nested;
mod openings;
mod orchestration;
mod packets;
mod postgres;
mod process;
mod purpose;
mod record;
mod refuse;
mod restart;
mod stream;
mod support;
mod translate;
mod tree_edges;
mod trees;
