//! Provides the settled facts of one run, to support deterministic calls so that
//! the config, a recorded run and the caller's overrides are combined in one place.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::super::config::configs_of;
use super::RunOptions;
use crate::commands::profile;
use crate::error::Error;
use crate::store::Store;
use crate::vendors::{Effort, Vendor, VendorName};

/// What one run is to do.
pub(in crate::commands) struct Plan {
    /// The step of the workflow a decision belongs to.
    pub(in crate::commands) step: Option<String>,
    pub(in crate::commands) purpose: String,
    pub(in crate::commands) label: Option<String>,
    pub(in crate::commands) config: String,
    pub(in crate::commands) config_file: String,
    pub(in crate::commands) vendor: &'static dyn Vendor,
    pub(in crate::commands) model: String,
    pub(in crate::commands) effort: Effort,
    /// Each of vendor, model and effort the caller overrode, with the value
    /// the config (or, for a resumed run, the recorded run) gave.
    pub(in crate::commands) overridden: Option<Value>,
    pub(in crate::commands) skills: Vec<String>,
    /// Where the skills came from: `config`, `concern` or `caller`.
    pub(in crate::commands) skills_from: String,
    /// The part the caller gave the agent, and its reason for the run.
    pub(in crate::commands) role: Option<String>,
    pub(in crate::commands) why: Option<String>,
    /// Set for a resumed run, whose session read the skills already.
    pub(in crate::commands) skills_version: Option<String>,
    pub(in crate::commands) cwd: PathBuf,
    pub(in crate::commands) session: Option<String>,
    /// The job and packet folder the run works for, from the caller's
    /// environment or, for a resumed run, from its record; the store names
    /// the packet by its id.
    pub(in crate::commands) job: Option<String>,
    pub(in crate::commands) packet: Option<String>,
}

/// The three fields a config gives and a caller may override.
struct Chosen {
    vendor: VendorName,
    model: String,
    effort: Effort,
}

/// Applies the caller's `--vendor`, `--model` and `--effort` to `given`, and
/// notes each value that was replaced.
fn with_overrides(given: Chosen, options: &RunOptions) -> (Chosen, Option<Value>) {
    let mut replaced = Map::new();
    let mut chosen = given;
    if let Some(vendor) = options.vendor.filter(|vendor| *vendor != chosen.vendor) {
        replaced.insert("vendor".to_owned(), chosen.vendor.as_str().into());
        chosen.vendor = vendor;
    }
    if let Some(model) = options.model.clone().filter(|model| *model != chosen.model) {
        replaced.insert("model".to_owned(), chosen.model.into());
        chosen.model = model;
    }
    if let Some(effort) = options.effort.filter(|effort| *effort != chosen.effort) {
        replaced.insert("effort".to_owned(), chosen.effort.as_str().into());
        chosen.effort = effort;
    }
    let overridden = (!replaced.is_empty()).then_some(Value::Object(replaced));
    (chosen, overridden)
}

/// Settles a run from the project's config, or with `--resume` from the
/// recorded run.
///
/// # Errors
/// The errors of the config, [`Error::RunNotFound`], [`Error::NoSession`],
/// [`Error::VendorMismatch`], and [`Error::Io`] for a directory that is missing.
pub(super) fn plan(cwd: &Path, options: &RunOptions, store: &Store) -> Result<Plan, Error> {
    match options.resume {
        Some(run) => resumed(run, options, store),
        None => from_config(cwd, options, store),
    }
}

/// The steps of the agents super-code starts itself at a job's end: the fix
/// of the merged tree, and the resolver of an apply.
pub(in crate::commands) const MEND: &str = "mend";
pub(in crate::commands) const RESOLVE: &str = "resolve";

pub(super) fn program_step(text: &str) -> Result<String, String> {
    match [MEND, RESOLVE].contains(&text) {
        true => Ok(text.to_owned()),
        false => Err(format!("a step is {MEND} or {RESOLVE}")),
    }
}

/// Where skills given with `--skills` came from: `concern` when the clean-up
/// orchestrator started the run and one concern of the table lists them all,
/// else `caller`.
fn skills_source(cwd: &Path, given: &[String], store: &Store) -> Result<String, Error> {
    let caller = match crate::halt::calling_run() {
        Some(run) => Some(store.run(Some(run))?),
        None => None,
    };
    if !caller.is_some_and(|run| run.purpose == super::CLEAN_ORCHESTRATION) {
        return Ok("caller".to_owned());
    }
    let table = crate::config::orchestration::Table::load(cwd).ok();
    let listed = table.is_some_and(|table| {
        table
            .clean()
            .concerns
            .iter()
            .any(|concern| given.iter().all(|skill| concern.skills.contains(skill)))
    });
    Ok(if listed { "concern" } else { "caller" }.to_owned())
}

fn from_config(cwd: &Path, options: &RunOptions, store: &Store) -> Result<Plan, Error> {
    let configs = configs_of(cwd)?;
    let config = &profile::inherited(options.config.as_deref());
    let resolved = match (&options.purpose, &options.tier) {
        (Some(purpose), _) => configs.resolve(config, purpose)?,
        (None, Some(tier)) => configs.resolve_tier(config, tier)?,
        (None, None) => unreachable!("clap requires --purpose or --tier unless --resume is given"),
    };
    let agent = resolved.agent;
    let given = Chosen {
        vendor: agent.vendor,
        model: agent.model,
        effort: agent.effort,
    };
    let (chosen, overridden) = with_overrides(given, options);
    let skills_from = match &options.skills {
        None => "config".to_owned(),
        Some(given) => skills_source(cwd, given, store)?,
    };
    Ok(Plan {
        step: options.step.clone(),
        purpose: resolved.purpose,
        label: options.label.clone(),
        config: resolved.config,
        config_file: resolved.file,
        vendor: chosen.vendor.vendor(),
        model: chosen.model,
        effort: chosen.effort,
        overridden,
        skills: options.skills.clone().unwrap_or(agent.skills),
        skills_from,
        role: options.role.clone(),
        why: options.why.clone(),
        skills_version: None,
        // The agent works where the command was started, not at the project's top.
        cwd: absolute(options.cwd.as_deref().unwrap_or(Path::new(".")))?,
        session: None,
        job: from_environment(JOB_VARIABLE),
        packet: from_environment(PACKET_VARIABLE).map(|dir| real_path(&dir)),
    })
}

/// The real path of a folder, as the store records packets; the text itself
/// when it names no folder.
fn real_path(dir: &str) -> String {
    fs::canonicalize(dir).map_or_else(|_| dir.to_owned(), |path| path.display().to_string())
}

/// A resumed run continues as it was recorded: the config is not read again,
/// so a config edited since cannot change a session half way.
fn resumed(run: i64, options: &RunOptions, store: &Store) -> Result<Plan, Error> {
    store.close_abandoned_runs()?;
    let recorded = store.run(Some(run))?;
    if let Some(job) = from_environment(JOB_VARIABLE)
        && recorded.job.as_ref() != Some(&job)
    {
        return Err(Error::CheckRefused {
            reason: "cannot resume a session outside this job".to_owned(),
        });
    }
    if recorded.status == "running" {
        return Err(Error::CheckRefused {
            reason: format!(
                "run {run} is active. Use `super-code message {run} <text>` to steer it"
            ),
        });
    }
    let unknown_vendor = || Error::UnknownVendor {
        run,
        vendor: recorded.vendor.clone(),
    };
    let vendor = VendorName::from_stored(&recorded.vendor).ok_or_else(unknown_vendor)?;
    if let Some(requested) = options.vendor
        && requested != vendor
    {
        return Err(Error::VendorMismatch {
            run,
            recorded: recorded.vendor,
            requested: requested.as_str(),
        });
    }
    let session = recorded.session_id.ok_or(Error::NoSession { run })?;
    let effort = Effort::from_stored(&recorded.effort).ok_or_else(unknown_vendor)?;
    let given = Chosen {
        vendor,
        model: recorded.model,
        effort,
    };
    let (chosen, overridden) = with_overrides(given, options);
    Ok(Plan {
        step: recorded.step,
        purpose: recorded.purpose,
        label: options.label.clone().or(recorded.label),
        config: recorded.config,
        config_file: recorded.config_file,
        vendor: chosen.vendor.vendor(),
        model: chosen.model,
        effort: chosen.effort,
        overridden,
        skills: recorded.skills,
        skills_from: recorded.skills_from.unwrap_or_else(|| "config".to_owned()),
        // A resumed agent keeps its part; the reason is the new turn's.
        role: options.role.clone().or(recorded.role),
        why: options.why.clone(),
        skills_version: recorded.skills_version,
        // A vendor finds a session by the directory it ran in.
        cwd: absolute(options.cwd.as_deref().unwrap_or(Path::new(&recorded.cwd)))?,
        session: Some(session),
        packet: match (&recorded.job, &recorded.packet) {
            (Some(job), Some(id)) => store
                .packets(job)?
                .into_iter()
                .find(|packet| packet.id == *id)
                .map(|packet| packet.dir),
            _ => None,
        },
        job: recorded.job,
    })
}

/// The variables that tie a run to the job and packet it works for.
pub(in crate::commands) const JOB_VARIABLE: &str = "SUPER_CODE_JOB";
pub(in crate::commands) const PACKET_VARIABLE: &str = "SUPER_CODE_PACKET";

fn from_environment(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn absolute(path: &Path) -> Result<PathBuf, Error> {
    fs::canonicalize(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}
