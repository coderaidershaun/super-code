//! Provides the flags that say where the records are, to support every command
//! that records or reads runs so that they all find the same store.

use std::path::{Path, PathBuf};

use crate::config::FOLDER;
use crate::error::Error;
use crate::store::Store;
use crate::store::place::{self, PROJECT_VARIABLE, Place, STORE_VARIABLE, URL_VARIABLE};

#[derive(clap::Args)]
pub(in crate::commands) struct StoreOptions {
    /// The Postgres database that holds the records, as a URL; it wins over --store [default: the one `super-code init` kept for this project, else the SQLite file]
    #[arg(long, env = URL_VARIABLE, value_name = "URL", hide_env_values = true)]
    database_url: Option<String>,
    /// Folder of the SQLite store, used when no database URL is set [default: .super-code in the project]
    #[arg(long, env = STORE_VARIABLE, value_name = "DIR")]
    store: Option<PathBuf>,
}

impl StoreOptions {
    /// Where this command line says the records of the project at `cwd` go.
    ///
    /// # Errors
    /// The errors of [`place::locate`].
    pub(in crate::commands) fn place(&self, cwd: &Path) -> Result<Place, Error> {
        place::locate(
            &project_folder(cwd),
            self.database_url.as_deref(),
            self.store.as_deref(),
        )
    }

    /// Opens the store this command line names, for the project at `cwd`.
    ///
    /// # Errors
    /// The errors of [`StoreOptions::place`] and of [`Store::open`].
    pub(in crate::commands) fn open(&self, cwd: &Path) -> Result<Store, Error> {
        Store::open(self.place(cwd)?)
    }
}

/// The `.super-code` folder of the project whose records these are: the one a
/// parent `super-code` named, else the project's at `cwd`.
pub(in crate::commands) fn project_folder(cwd: &Path) -> PathBuf {
    match std::env::var_os(PROJECT_VARIABLE) {
        Some(folder) if !folder.is_empty() => PathBuf::from(folder),
        _ => cwd.join(FOLDER),
    }
}
