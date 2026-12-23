//! Provides the configuration chosen for a job, to support independent CLI turns
//! so that even a new shell uses the same vendors as the lead.

use std::fs;
use std::io::Write;
use std::path::Path;

use crate::config::DEFAULT_NAME;
use crate::error::Error;
use crate::store::Store;

pub(in crate::commands) const VARIABLE: &str = "SUPER_CODE_CONFIG";
pub(in crate::commands) const LEAD_FILE: &str = "lead.json";
const NAME_FILE: &str = "config-name.txt";

/// The lead starts outside the recorder. New jobs keep its identity in
/// the store as well as the local folder used by earlier versions.
#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub(in crate::commands) struct Lead {
    pub(in crate::commands) vendor: String,
    pub(in crate::commands) model: Option<String>,
    pub(in crate::commands) effort: Option<String>,
    pub(in crate::commands) skills: Vec<String>,
    pub(in crate::commands) session_id: Option<String>,
}

impl Lead {
    pub(in crate::commands) fn read(job: &crate::store::JobRecord) -> Result<Option<Self>, Error> {
        if let Some(value) = &job.lead {
            return serde_json::from_value(value.clone())
                .map(Some)
                .map_err(|error| Error::Job {
                    job: job.id.clone(),
                    problem: format!("the stored lead record is invalid. {error}"),
                });
        }
        let path = Path::new(&job.dir).join(LEAD_FILE);
        let data = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(Error::Io { path, source }),
        };
        serde_json::from_slice(&data)
            .map(Some)
            .map_err(|error| Error::Io {
                path,
                source: std::io::Error::other(error),
            })
    }
}

/// A command-line choice wins. A child inherits the parent's resolved name,
/// even when its own purpose came from the fallback config.
pub(in crate::commands) fn inherited(
    project: &Path,
    explicit: Option<&str>,
) -> Result<String, Error> {
    let selected = explicit.map(str::to_owned).or_else(|| {
        std::env::var(VARIABLE)
            .ok()
            .filter(|name| !name.trim().is_empty())
    });
    if let Some(name) = selected {
        return Ok(name);
    }
    Ok(read(&project.join(crate::config::FOLDER))?.unwrap_or_else(|| DEFAULT_NAME.to_owned()))
}

/// The master fixes a job's profile at assignment. For standalone jobs
/// an explicit selection at ready supersedes the one at start.
pub(in crate::commands) fn selected(
    store: &Store,
    project: &Path,
    dir: &Path,
    explicit: Option<&str>,
) -> Result<String, Error> {
    if let Some(job) = crate::packets::job_of_dir(dir)
        && let Some(master) = store.master_for_job(&job)?
    {
        let assigned = store
            .assignments(master)?
            .into_iter()
            .find(|(id, _)| id == &job)
            .ok_or_else(|| Error::Job {
                job: job.clone(),
                problem: "missing master assignment".to_owned(),
            })?
            .1;
        if explicit.is_some_and(|name| name != assigned.config)
            || read(dir)?.is_some_and(|name| name != assigned.config)
        {
            return Err(Error::Job {
                job,
                problem: format!(
                    "master {master} assigned profile {}. Use that profile throughout this job",
                    assigned.config
                ),
            });
        }
        return Ok(assigned.config);
    }
    if let Some(name) = explicit {
        return Ok(name.to_owned());
    }
    match read(dir)? {
        Some(saved) => Ok(saved),
        None => inherited(project, None),
    }
}

pub(in crate::commands) fn read(dir: &Path) -> Result<Option<String>, Error> {
    let path = dir.join(NAME_FILE);
    match fs::read_to_string(&path) {
        Ok(text) if !text.trim().is_empty() => Ok(Some(text.trim().to_owned())),
        Ok(_) => Err(Error::NotDone {
            text: format!("{} has no config name", path.display()),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Io { path, source }),
    }
}

/// The local choice is ignored by Git. Existing jobs keep the name saved
/// in their own directory regardless of any later init.
pub(in crate::commands) fn activate(project: &Path, name: &str) -> Result<(), Error> {
    let folder = project.join(crate::config::FOLDER);
    if name == DEFAULT_NAME && !folder.join(NAME_FILE).exists() {
        return Ok(());
    }
    remember(&folder, name)
}

pub(in crate::commands) fn remember(dir: &Path, config: &str) -> Result<(), Error> {
    let path = dir.join(NAME_FILE);
    if crate::commands::links::is_symlink(&path) {
        return Err(Error::NotDone {
            text: format!("{} is a symbolic link", path.display()),
        });
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let io = |source| Error::Io {
        path: path.clone(),
        source,
    };
    let mut file = fs::File::create_new(&temp).map_err(io)?;
    let written = writeln!(file, "{config}").and_then(|()| fs::rename(&temp, &path));
    if written.is_err() {
        let _ = fs::remove_file(temp);
    }
    written.map_err(io)
}

/// Use the project the parent started from to resolve a child in a worktree.
/// An ignored local config need not be copied into every worker's checkout.
pub(in crate::commands) fn project<'a>(cwd: &'a Path, store: &'a Store) -> &'a Path {
    if std::env::var_os(crate::store::place::PROJECT_VARIABLE).is_some() {
        store.folder().parent().unwrap_or(cwd)
    } else {
        cwd
    }
}
