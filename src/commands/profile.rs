//! Provides the configuration chosen for a job, to support independent CLI turns
//! so that even a new shell uses the same vendors as the lead.

use std::fs;
use std::path::Path;

use crate::config::DEFAULT_NAME;
use crate::error::Error;
use crate::store::Store;

pub(super) const VARIABLE: &str = "SUPER_CODE_CONFIG";
pub(super) const LEAD_FILE: &str = "lead.json";
const NAME_FILE: &str = "config-name.txt";

/// A command-line choice wins. A child inherits the parent's resolved name,
/// even when its own purpose came from the fallback config.
pub(super) fn inherited(explicit: Option<&str>) -> String {
    explicit
        .map(str::to_owned)
        .or_else(|| {
            std::env::var(VARIABLE)
                .ok()
                .filter(|name| !name.trim().is_empty())
        })
        .unwrap_or_else(|| DEFAULT_NAME.to_owned())
}

/// An explicit selection at ready supersedes the one at start. Never silently
/// switch a job to the default vendor when a saved selection fails to read.
pub(super) fn selected(dir: &Path, explicit: Option<&str>) -> Result<String, Error> {
    if let Some(name) = explicit {
        return Ok(name.to_owned());
    }
    let path = dir.join(NAME_FILE);
    match fs::read_to_string(&path) {
        Ok(text) if !text.trim().is_empty() => Ok(text.trim().to_owned()),
        Ok(_) => Err(Error::NotDone {
            text: format!("{} has no config name", path.display()),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(inherited(None)),
        Err(source) => Err(Error::Io { path, source }),
    }
}

pub(super) fn remember(dir: &Path, config: &str) -> Result<(), Error> {
    let path = dir.join(NAME_FILE);
    if super::links::is_symlink(&path) {
        return Err(Error::NotDone {
            text: format!("{} is a symbolic link", path.display()),
        });
    }
    fs::write(&path, format!("{config}\n")).map_err(|source| Error::Io { path, source })
}

/// Use the project the parent started from to resolve a child in a worktree.
/// An ignored local config need not be copied into every worker's checkout.
pub(super) fn project<'a>(cwd: &'a Path, store: &'a Store) -> &'a Path {
    if std::env::var_os(crate::store::place::PROJECT_VARIABLE).is_some() {
        store.folder().parent().unwrap_or(cwd)
    } else {
        cwd
    }
}
