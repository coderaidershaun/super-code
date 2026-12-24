//! Provides the settled facts of one run, to support deterministic calls so that
//! the config, a recorded run and the caller's overrides are combined in one place.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::super::config::configs_of;
use super::RunOptions;
use crate::commands::profile;
use crate::error::Error;
use crate::store::{PacketRecord, Store};
use crate::vendors::Interruption::{Context, SessionExpired};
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
    pub(in crate::commands) recovering_worker: bool,
    /// The job and packet folder the run works for, from the caller's
    /// environment or, for a resumed run, from its record; the store names
    /// the packet by its id.
    pub(in crate::commands) job: Option<String>,
    /// The master's generation when the command first resolved its job.
    pub(in crate::commands) generation: Option<i64>,
    pub(in crate::commands) packet: Option<PacketRecord>,
    pub(in crate::commands) packet_owner: Option<i64>,
    pub(in crate::commands) checkpoint_after: Option<i64>,
}

const HELPER: &str = crate::store::NewRun::HELPER;
const WRITER: &str = crate::store::NewRun::HELPER_WRITE;

pub(in crate::commands) fn is_helper_step(step: Option<&str>) -> bool {
    matches!(step, Some(HELPER | WRITER))
}

impl Plan {
    pub(super) fn is_validation_review(&self) -> bool {
        self.step.as_deref() == Some(crate::commands::decision::step::REVIEW_VALIDATION)
    }

    pub(super) fn is_helper(&self) -> bool {
        is_helper_step(self.step.as_deref())
    }

    pub(super) fn helper_writes(&self) -> bool {
        self.step.as_deref() == Some(WRITER)
    }

    // The recorded step follows every continuation. A caller cannot turn
    // another session into a helper by adding a flag to its resume command.
    pub(super) fn require_helper_owner(&self, store: &Store) -> Result<(), Error> {
        if self.packet.is_some() || self.checkpoint_after.is_some() || self.packet_owner.is_some() {
            return Err(Error::CheckRefused {
                reason: "a helper cannot own a workflow step or work inside a packet".into(),
            });
        }
        if self.helper_writes() {
            if self.job.is_some() {
                return Err(Error::CheckRefused {
                    reason: "only standalone helpers may use --write. Delegate job edits through the packet workflow".into(),
                });
            }
            if self.role.as_deref() == Some("reader") {
                return Err(Error::CheckRefused {
                    reason: "a reader cannot be a writing helper. Start a fresh read-only helper without --write".into(),
                });
            }
        }
        if let Some(job) = &self.job {
            if from_environment(JOB_VARIABLE).as_ref() == Some(job)
                && crate::commands::master::caller_leads(store, job)?
                && let Some(parent) = crate::halt::calling_run()
            {
                let lead = store.run(Some(parent))?;
                if crate::process::alive(lead.recorder_pid) && lead.config == self.config {
                    return Ok(());
                }
            }
            return Err(Error::CheckRefused {
                reason: format!(
                    "only the active code-lead of job {job} can consult this helper with its assigned config"
                ),
            });
        }
        if std::env::var_os(crate::halt::RUN_VARIABLE).is_some() {
            return Err(Error::CheckRefused {
                reason: "only an interactive caller can start a standalone helper".into(),
            });
        }
        Ok(())
    }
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
    let mut plan = match options.resume {
        Some(run) => resumed(run, options, store)?,
        None => from_config(cwd, options, store)?,
    };
    if options.resume.is_some()
        && let Some(dir) = from_environment(PACKET_VARIABLE)
        && plan.packet.as_ref().map(|p| &p.dir) != Some(&real_path(&dir))
    {
        return Err(Error::CheckRefused {
            reason: "cannot resume a session outside this packet".to_owned(),
        });
    }
    if let Some(packet) = &plan.packet {
        if plan.job.as_ref().is_some_and(|job| *job != packet.job) {
            return Err(Error::CheckRefused {
                reason: "the packet belongs to another job".to_owned(),
            });
        }
        plan.job = Some(packet.job.clone());
    } else if options.packet_owner.is_some() {
        return Err(Error::CheckRefused {
            reason: "a packet owner needs a registered packet".to_owned(),
        });
    }
    // Keep this value through prompt input, delegated decisions and skills.
    // Registering against a new generation would undo a stop and release.
    plan.generation = super::generation(store, plan.job.as_deref())?;
    if plan.generation.is_some()
        && let Some(job) = &plan.job
    {
        store.require_job_slot(job)?;
    }
    if plan.is_helper() {
        plan.require_helper_owner(store)?;
    } else if let Some(job) = from_environment(JOB_VARIABLE)
        && crate::commands::master::caller_leads(store, &job)?
        && (plan.job.as_deref() != Some(&job)
            || (plan.packet_owner.is_none() && plan.checkpoint_after.is_none()))
    {
        return Err(Error::CheckRefused {
            reason: format!(
                "the code-lead must delegate through `super-code packets start {job}` after review or use `super-code run --helper --tier standard` for a consultation"
            ),
        });
    }
    if let Some(job) = &plan.job
        && plan.checkpoint_after.is_none()
        && (plan.purpose == super::CLEAN_ORCHESTRATION
            || matches!(plan.step.as_deref(), Some(MEND | RESOLVE | PLAN)))
        && store.job(job)?.is_some()
    {
        return Err(super::Checkpoint::managed_only(job, &plan));
    }
    Ok(plan)
}

pub(in crate::commands) const PLAN: &str = "plan";
pub(in crate::commands) const MEND: &str = "mend";
pub(in crate::commands) const RESOLVE: &str = "resolve";

pub(super) fn program_step(text: &str) -> Result<String, String> {
    match [PLAN, MEND, RESOLVE].contains(&text) {
        true => Ok(text.to_owned()),
        false => Err(format!("a step is {PLAN}, {MEND} or {RESOLVE}")),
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
    let config = &profile::inherited(cwd, options.config.as_deref())?;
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
    let job = from_environment(JOB_VARIABLE);
    let step = if options.helper {
        Some(if options.write { WRITER } else { HELPER }.to_owned())
    } else {
        options.step.clone()
    };
    Ok(Plan {
        step,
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
        recovering_worker: false,
        job,
        generation: None,
        packet: inherited_packet(store)?,
        packet_owner: options.packet_owner,
        checkpoint_after: options.checkpoint_after,
    })
}

/// An explicitly separate store can receive the outer job environment
/// without having its records. Never ignore a missing packet of a local job.
pub(in crate::commands) fn inherited_packet(store: &Store) -> Result<Option<PacketRecord>, Error> {
    let Some(dir) = from_environment(PACKET_VARIABLE) else {
        return Ok(None);
    };
    let dir = real_path(&dir);
    if let Some(packet) = store.packet_by_dir(&dir)? {
        return Ok(Some(packet));
    }
    if crate::halt::calling_run().is_some()
        && let Some(job) = from_environment(JOB_VARIABLE)
        && store.job(&job)?.is_none()
    {
        return Ok(None);
    }
    Err(Error::PacketUnknown { dir: dir.into() })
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
    if recorded.step.as_deref() == Some(crate::commands::decision::step::REVIEW_VALIDATION) {
        return Err(Error::CheckRefused {
            reason: format!(
                "run {run} is an independent validation review. Request a new review with `check repair` or `halt clear` after resolving the interruption"
            ),
        });
    }
    if recorded.skills_from.as_deref() == Some("concern:review")
        && options.role.as_deref().is_some_and(|role| role != "critic")
    {
        return Err(Error::CheckRefused {
            reason: "a review continuation must remain a critic".into(),
        });
    }
    if recorded.status == "running" {
        return Err(Error::CheckRefused {
            reason: format!(
                "run {run} is active. Use `super-code message {run} <text>` to steer it"
            ),
        });
    }
    if let Some(job) = &recorded.job {
        store.require_latest(job, run)?;
    }
    if recorded.packet.is_none()
        && let (Some(job), Some(parent)) = (&recorded.job, recorded.parent)
    {
        super::limits::require_cleanup_owner(store, job, parent)?;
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
    let saved = recorded
        .session_id
        .filter(|id| crate::vendors::event::valid_session_id(id));
    // A managed launch brings its own checkpoint or packet handoff even
    // when the vendor never identified the preceding conversation.
    let managed = options.packet_owner.is_some() || options.checkpoint_after.is_some();
    let session = if options.fresh
        || matches!(recorded.interruption, Some(Context | SessionExpired))
        || (saved.is_none() && (managed || recorded.interruption.is_some()))
    {
        None
    } else {
        Some(saved.ok_or(Error::NoSession { run })?)
    };
    let cwd = absolute(options.cwd.as_deref().unwrap_or(Path::new(&recorded.cwd)))?;
    if (recorded.job.is_some() || session.is_some() || is_helper_step(recorded.step.as_deref()))
        && cwd != Path::new(&recorded.cwd)
    {
        return Err(Error::CheckRefused {
            reason: format!("run {run} must resume in its original checkout. Omit --cwd"),
        });
    }
    let effort = Effort::from_stored(&recorded.effort).ok_or_else(unknown_vendor)?;
    let given = Chosen {
        vendor,
        model: recorded.model,
        effort,
    };
    let (chosen, overridden) = with_overrides(given, options);
    Ok(Plan {
        recovering_worker: recorded.interruption.is_some()
            && recorded.job.is_some()
            && recorded.step.is_none()
            && !matches!(
                recorded.purpose.as_str(),
                super::ORCHESTRATION | super::CLEAN_ORCHESTRATION
            ),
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
        cwd,
        session,
        packet_owner: options.packet_owner,
        checkpoint_after: options.checkpoint_after,
        packet: match (&recorded.job, &recorded.packet) {
            (Some(job), Some(id)) => Some(
                store
                    .packets(job)?
                    .into_iter()
                    .find(|packet| packet.id == *id)
                    .ok_or_else(|| Error::CheckRefused {
                        reason: format!("packet {id} of job {job} is missing"),
                    })?,
            ),
            _ => None,
        },
        job: recorded.job,
        generation: None,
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
