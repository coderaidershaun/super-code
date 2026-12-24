//! Provides local store settings and identity, to support shared databases so that projects
//! keep separate records and private connection details.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::postgres::Endpoint;
use super::sqlite::DATABASE_FILE;
use crate::config::ensure_folder;
use crate::error::Error;

/// Claim one workflow directory until the returned handle drops. A waiter
/// can poll on contention. An unreadable directory is an actual I/O failure.
pub(crate) fn try_lock_folder(folder: &Path) -> Result<Option<fs::File>, Error> {
    let io = |source| Error::Io {
        path: folder.to_owned(),
        source,
    };
    let file = fs::File::open(folder).map_err(io)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(source)) => Err(io(source)),
    }
}

/// Serialize short registrations, but never wait indefinitely on a lock
/// a calling validation command may already hold.
pub(crate) fn lock_folder(folder: &Path, what: &str) -> Result<fs::File, Error> {
    use std::time::{Duration, Instant};

    let started = Instant::now();
    loop {
        if let Some(file) = try_lock_folder(folder)? {
            return Ok(file);
        }
        if started.elapsed() >= Duration::from_secs(2) {
            return Err(Error::CheckRefused {
                reason: format!("{what} is busy. Retry after the current operation ends"),
            });
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The variable that names the database, below `--database-url` and above
/// the project's own file; `super-code` sets it for every run it starts.
pub const URL_VARIABLE: &str = "SUPER_CODE_DATABASE_URL";
/// The variable `super-code` sets for every run it starts to the `.super-code`
/// folder of the project, so a run in a worktree records as that project.
pub const PROJECT_VARIABLE: &str = "SUPER_CODE_PROJECT";
/// The variable that names the folder of the SQLite store when no database
/// URL is set; `super-code` sets it for every run it starts.
pub const STORE_VARIABLE: &str = "SUPER_CODE_STORE";
/// The project's own setting, in `.super-code/`, whose `.gitignore` lets
/// through only itself and the configs.
pub const SETTINGS_FILE: &str = "database.yaml";

const HEADER: &str = "# super-code's database for this project. Git never picks this file up: the URL\n\
                      # may hold a password. `project` keeps this project's records apart from others.\n";

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Settings {
    project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

/// Where a project's records go.
#[derive(Clone, Debug)]
pub struct Place {
    /// The project's `.super-code` folder.
    pub folder: PathBuf,
    pub kept: Kept,
}

/// The back end of a project's records.
#[derive(Clone, Debug)]
pub enum Kept {
    /// The SQLite store in this folder, as a real path.
    File(PathBuf),
    /// The Postgres database at `url`, where the project is `id`.
    Database { url: String, id: String },
}

impl Place {
    /// Where the records are, for a person: the file, or the database
    /// without its password.
    ///
    /// # Errors
    /// [`Error::DatabaseUrl`] for a URL that cannot be read.
    pub fn shown(&self) -> Result<String, Error> {
        match &self.kept {
            Kept::File(folder) => Ok(folder.join(DATABASE_FILE).display().to_string()),
            Kept::Database { url, .. } => Endpoint::parse(url)
                .map(|endpoint| endpoint.shown().to_owned())
                .map_err(|reason| Error::DatabaseUrl { reason }),
        }
    }
}

/// The project whose `.super-code` folder is `folder`: in the Postgres
/// database of the URL `url` (from `--database-url` or its variable), else
/// of the project's own file; with no URL at all, in the SQLite store in
/// `store` (from `--store` or its variable), else in `folder`.
///
/// # Errors
/// [`Error::Io`] when a folder cannot be made or the settings cannot be read
/// or written.
pub fn locate(folder: &Path, url: Option<&str>, store: Option<&Path>) -> Result<Place, Error> {
    let url = match url.map(str::trim).filter(|url| !url.is_empty()) {
        Some(url) => Some(url.to_owned()),
        None => saved_url(folder)?,
    };
    let Some(url) = url.filter(|url| !url.trim().is_empty()) else {
        let records = real_folder(store.unwrap_or(folder))?;
        let folder = match store {
            None => records.clone(),
            Some(_) => fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf()),
        };
        return Ok(Place {
            folder,
            kept: Kept::File(records),
        });
    };
    let folder = real_folder(folder)?;
    let id = read_or_make(&folder)?.project;
    Ok(Place {
        folder,
        kept: Kept::Database { url, id },
    })
}

/// Makes the folder when it is missing, and names it by its real path so
/// that a child in another folder finds the same one.
///
/// # Errors
/// [`Error::Io`] if the folder cannot be made.
pub fn real_folder(folder: &Path) -> Result<PathBuf, Error> {
    // The folder holds the database's password, so Git must never pick it up.
    let made = ensure_folder(folder).and_then(|()| fs::canonicalize(folder));
    made.map_err(|source| Error::Io {
        path: folder.to_path_buf(),
        source,
    })
}

/// The URL the project's own file holds, if any.
///
/// # Errors
/// [`Error::Io`] when the file is there and cannot be read.
pub fn saved_url(folder: &Path) -> Result<Option<String>, Error> {
    Ok(read(folder)?.and_then(|settings| settings.url))
}

/// Keeps `url` in the project's own file, readable by its owner only.
/// Returns whether the file changed.
///
/// # Errors
/// [`Error::Io`] when the file cannot be written.
pub fn save_url(folder: &Path, url: &str) -> Result<bool, Error> {
    let mut settings = read_or_make(folder)?;
    if settings.url.as_deref() == Some(url) {
        return Ok(false);
    }
    settings.url = Some(url.to_owned());
    let temporary = write_private(folder, &settings)?;
    let path = folder.join(SETTINGS_FILE);
    if let Err(source) = fs::rename(&temporary, &path) {
        let _ = fs::remove_file(&temporary);
        return Err(Error::Io { path, source });
    }
    Ok(true)
}

/// The settings, made with a new identity when there are none. Two commands
/// that start at once must not each make one: the file appears whole, by a
/// link that fails when it is there already, and the loser reads the winner's.
fn read_or_make(folder: &Path) -> Result<Settings, Error> {
    if let Some(settings) = read(folder)? {
        return Ok(settings);
    }
    let settings = Settings {
        project: new_identity(folder)?,
        url: None,
    };
    let temporary = write_private(folder, &settings)?;
    let path = folder.join(SETTINGS_FILE);
    let linked = fs::hard_link(&temporary, &path);
    let _ = fs::remove_file(&temporary);
    match linked {
        Ok(()) => Ok(settings),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => read(folder)?
            .ok_or_else(|| Error::Io {
                path: path.clone(),
                source: error,
            }),
        Err(source) => Err(Error::Io { path, source }),
    }
}

fn read(folder: &Path) -> Result<Option<Settings>, Error> {
    let path = folder.join(SETTINGS_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(Error::Io { path, source }),
    };
    serde_yaml_ng::from_str(&text)
        .map(Some)
        .map_err(|error| Error::Io {
            path,
            source: std::io::Error::other(format!(
                "not the settings super-code writes ({error}); delete it and run `super-code init`"
            )),
        })
}

/// Writes the settings to a file of their own beside the real one, which
/// only its owner can read, and returns its path.
fn write_private(folder: &Path, settings: &Settings) -> Result<PathBuf, Error> {
    // Threads in one process may open the same project concurrently. Each
    // writer needs a private inode until the completed settings are published.
    let path = folder.join(format!(".{SETTINGS_FILE}.{}", new_identity(folder)?));
    let yaml = serde_yaml_ng::to_string(settings).map_err(|error| Error::Io {
        path: path.clone(),
        source: std::io::Error::other(error.to_string()),
    })?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(io(&path))?;
    if let Err(source) = file.write_all(format!("{HEADER}{yaml}").as_bytes()) {
        let _ = fs::remove_file(&path);
        return Err(Error::Io { path, source });
    }
    Ok(path)
}

/// Identifies one project or operation across process and connection boundaries.
pub(crate) fn new_identity(folder: &Path) -> Result<String, Error> {
    let mut bytes = [0_u8; 16];
    let source = Path::new("/dev/urandom");
    fs::File::open(source)
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|source| Error::Io {
            path: folder.to_path_buf(),
            source,
        })?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_path_buf(),
        source,
    }
}
