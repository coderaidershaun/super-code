//! Provides the one project root that every command works from, to support a
//! `super-code` run from any subfolder so that it finds the project's configs
//! and store instead of making new ones where it stands.

use std::path::{Path, PathBuf};

use super::FOLDER;
use crate::packets::git;

/// The project of a command started in `start`: the nearest folder, from
/// `start` up to the top of its git working tree, that holds a `.super-code`
/// folder; else that top; else `start`. A project nested in a larger
/// repository keeps its own `.super-code`. Outside git the search stops at
/// the home folder, whose own `.super-code` would claim every folder below.
#[must_use]
pub fn project_root(start: &Path) -> PathBuf {
    let start = std::fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
    let top = git::top(&start)
        .ok()
        .and_then(|top| std::fs::canonicalize(top).ok());
    let home = std::env::var_os("HOME").map(PathBuf::from);
    for dir in start.ancestors() {
        if top.is_none() && home.as_deref() == Some(dir) {
            break;
        }
        if dir.join(FOLDER).is_dir() {
            return dir.to_path_buf();
        }
        if top.as_deref() == Some(dir) {
            break;
        }
    }
    top.unwrap_or(start)
}
