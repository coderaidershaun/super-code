//! Provides `super-code start`, the first step of a job typed as `/super-code <request>`,
//! to support a lead in any vendor's session so that it receives the request
//! fitted to its model, its skill files and a job folder before it does anything.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use super::config::configs_of;
use super::fit::{self, Calls};
use super::packets::choice::note_config_created;
use super::run::prompt::read_prompt;
use super::stdout::print_to_stdout;
use super::store_options::StoreOptions;
use crate::config::prompt::Receiver;
use crate::config::{Configs, DEFAULT_NAME, FOLDER, Resolved};
use crate::error::Error;
use crate::skills;
use crate::vendors::{Effort, VendorName, harness_of_environment};

/// The purpose of the agent that receives a person's request: the lead.
pub const LEAD: &str = "code-lead";

/// Start a job from a person's request: fit it to the lead's model, make a job folder, and print the lead's task with its skill files.
#[derive(clap::Args)]
#[command(after_help = "\
This is what `/super-code <request>` runs; `super-code init` writes that command for each
vendor. The lead is the agent of the session the command runs in.

Its vendor is --vendor, else the vendor whose session runs this command (found from the
environment). Its model and effort are --model and --effort, else what the session exposes
(Claude Code: the effort), else the purpose code-lead of the config when that names
the same vendor. What is still unknown takes the vendor's notes in config-prompt.yaml.

The request is checked by system-1 and, on yes, rewritten by prompt-improve with the notes of
config-prompt.yaml. The job folder .super-code/jobs/<N>/ holds prompt.md, the request as typed, and
improved.md when it was rewritten; the lead saves the brief there as brief.md.

stdout: the note that names the skill files of code-lead, the job folder, and the
task. Notes on stderr. A check or improver that fails is reported on stderr and does not
stop the job. Skills of code-lead that cannot be fetched do: no job is started, and the
error says what to install or fix.")]
pub struct StartOptions {
    /// The vendor of the lead's session [default: found from the environment]
    #[arg(long, value_enum)]
    vendor: Option<VendorName>,

    /// The lead's model, in the vendor's own naming
    #[arg(long)]
    model: Option<String>,

    /// The lead's effort
    #[arg(long, value_enum)]
    effort: Option<Effort>,

    /// The config to read code-lead, system-1 and prompt-improve from [default: default]
    #[arg(long, value_name = "NAME")]
    config: Option<String>,

    /// Read the request from this file
    #[arg(long, value_name = "FILE", conflicts_with = "request")]
    prompt_file: Option<PathBuf>,

    #[command(flatten)]
    store: StoreOptions,

    /// The person's request; with `-` or none it is read from stdin
    request: Option<String>,
}

/// # Errors
/// [`Error::NoHarness`] when the vendor is neither given nor found, and the
/// errors of reading the request, the store, the configs and the job folder.
pub fn run(cwd: &Path, options: StartOptions) -> Result<(), Error> {
    let request = read_prompt(options.request.as_deref(), options.prompt_file.as_deref())?;
    let request = request.trim_end();
    let cwd = &fs::canonicalize(cwd).map_err(|source| Error::Io {
        path: cwd.to_path_buf(),
        source,
    })?;
    let store = options.store.open(cwd)?;
    // The fitting below never fails, so a halt must be met here, not in it.
    crate::halt::refuse_if_open(&store)?;
    let config = &super::profile::inherited(options.config.as_deref());
    let default_config = Configs::of(cwd).path(DEFAULT_NAME);
    let had_default = default_config.exists();
    // The lead's skills first: without them it runs the whole job worse and
    // nobody is told, and nothing has started yet that a halt would stop.
    let not_started = |problem: String, fix: &str| Error::NotDone {
        text: format!("no job was started: {problem}. {fix}, then give the request again"),
    };
    let lead = configs_of(cwd)?.resolve(config, LEAD).map_err(|error| {
        let fix = "Fix the config (`super-code config check` names the fault)";
        not_started(error.to_string(), fix)
    })?;
    let preface = skills::ingest(cwd, &lead.agent.skills)
        .map_err(|error| {
            let fix = "The lead needs its skills, so install or update `super-skills`";
            not_started(error.to_string(), fix)
        })?
        .map(|ingested| ingested.preface());
    let receiver = receiver(&options, &lead)?;
    crate::packets::git::ensure_repository(cwd)
        .map_err(|error| not_started(error.to_string(), "Check git and the project folder"))?;

    // The folder first, so that the runs that check the request show under its job.
    let job = create_job(cwd)?;
    let id = job
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    super::profile::remember(&job, config)?;
    let details = serde_json::json!({
        "vendor": receiver.vendor.as_str(), "model": receiver.model,
        "effort": receiver.effort.map(|effort| effort.as_str()), "skills": lead.agent.skills,
    });
    write(&job.join(super::profile::LEAD_FILE), &details.to_string())?;
    write(&job.join("prompt.md"), request)?;
    store.ensure_job(id, &job.display().to_string())?;
    let calls = Calls {
        cwd,
        store: &store,
        config,
        job: job.file_name().and_then(|name| name.to_str()),
        step: super::decision::step::FIT_REQUEST,
        subject: "the request",
    };
    let fitted = fit::improve(&calls, &receiver, request);
    warn(&format!("note: {}", fitted.note));
    for advice in &fitted.advice {
        warn(&format!("advice: {advice}"));
    }

    if !had_default {
        // The confirmation screen tells the person the file is new to this job.
        note_config_created(&job, &default_config)?;
    }
    if fitted.is_improved() {
        write(&job.join("improved.md"), &fitted.prompt)?;
    }

    let job = job.strip_prefix(cwd).unwrap_or(&job).display().to_string();
    let presence = match receiver.attended {
        true => "",
        false => "No person is present in this session.\n",
    };
    print_to_stdout(&format!(
        "{}Job folder: {job}\n{presence}\n{}\n",
        preface.unwrap_or_default(),
        fitted.prompt.trim_end()
    ))
}

/// A line on stderr. stdout is the task, so stderr is where the person and
/// the lead learn what was done; it cannot carry an error further.
fn warn(line: &str) {
    let _ = writeln!(std::io::stderr(), "{}", line.replace(['\r', '\n'], " "));
}

/// The lead as far as it is known. The config's model and effort are
/// used only when the config names the vendor of this session.
fn receiver(options: &StartOptions, lead: &Resolved) -> Result<Receiver, Error> {
    let vendor = options
        .vendor
        .or_else(harness_of_environment)
        .ok_or(Error::NoHarness)?;
    let harness = vendor.vendor().facts().harness.as_ref();
    let variable = |name: Option<&str>| std::env::var(name?).ok();
    let session_effort = harness
        .and_then(|harness| variable(harness.effort_variable))
        .and_then(|effort| Effort::from_stored(effort.trim()));
    let attended = harness
        .and_then(|harness| variable(harness.attended_variable))
        .is_none_or(|attended| attended.trim() != "0");
    let configured = Some(&lead.agent).filter(|agent| agent.vendor == vendor);
    Ok(Receiver {
        vendor,
        model: options
            .model
            .clone()
            .or_else(|| configured.map(|agent| agent.model.clone())),
        effort: options
            .effort
            .or(session_effort)
            .or_else(|| configured.map(|agent| agent.effort)),
        attended,
    })
}

/// Makes the next numbered folder under `.super-code/jobs/`.
fn create_job(cwd: &Path) -> Result<PathBuf, Error> {
    let jobs = cwd.join(FOLDER).join("jobs");
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| Error::Io { path, source }
    };
    crate::config::ensure_folder(&cwd.join(FOLDER)).map_err(io(&cwd.join(FOLDER)))?;
    fs::create_dir_all(&jobs).map_err(io(&jobs))?;
    let highest = fs::read_dir(&jobs)
        .map_err(io(&jobs))?
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    // Another job may take a number between the read and the create.
    for number in highest + 1.. {
        let job = jobs.join(number.to_string());
        match fs::create_dir(&job) {
            Ok(()) => return Ok(job),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(source) => return Err(Error::Io { path: job, source }),
        }
    }
    unreachable!("the numbers do not run out")
}

fn write(path: &Path, text: &str) -> Result<(), Error> {
    fs::write(path, format!("{}\n", text.trim_end())).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}
