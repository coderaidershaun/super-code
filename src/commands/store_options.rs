//! Provides the one flag that says where the run store is, to support every
//! command that records or reads runs so that they all find the same store.

use std::path::{Path, PathBuf};

use crate::config::FOLDER;
use crate::error::Error;
use crate::store::Store;

#[derive(clap::Args)]
pub struct StoreOptions {
    /// Folder of the run store [default: .super-code in the project: the nearest folder up to the git top that holds one, else the git top]
    #[arg(long, env = "SUPER_CODE_STORE", value_name = "DIR")]
    store: Option<PathBuf>,
}

impl StoreOptions {
    /// Opens the store this command line names, or the default one under `cwd`.
    ///
    /// # Errors
    /// The errors of [`Store::open`].
    pub(super) fn open(&self, cwd: &Path) -> Result<Store, Error> {
        match &self.store {
            Some(folder) => Store::open(folder),
            None => Store::open(&cwd.join(FOLDER)),
        }
    }
}
