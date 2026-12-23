//! Provides job creation for the interactive lead, to support any host CLI so that each request
//! keeps its own folder, profile and skills.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use crate::commands::config::configs_of;
use crate::commands::fit::{self, Calls};
use crate::commands::packets::choice::note_config_created;
use crate::commands::run::read_prompt;
use crate::commands::stdout::print_to_stdout;
use crate::commands::store_options::StoreOptions;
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
    /// Recognize the installed entry's exact `resume N` control before creating a job
    #[arg(long, hide = true)]
    from_skill: bool,

    /// The vendor of the lead's session [default: found from the environment]
    #[arg(long, value_enum)]
    vendor: Option<VendorName>,

    /// The interactive lead's provider session ID, when known [default: host thread ID if available]
    #[arg(long, value_name = "ID", value_parser = session_id)]
    session_id: Option<String>,

    /// The lead's model, in the vendor's own naming
    #[arg(long)]
    model: Option<String>,

    /// The lead's effort
    #[arg(long, value_enum)]
    effort: Option<Effort>,

    /// The config to read code-lead, system-1 and prompt-improve from [default: inherited or local selection]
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
    if std::env::var_os(crate::halt::RUN_VARIABLE).is_some() {
        return Err(Error::CheckRefused {
            reason: "only an interactive session starts a job. Continue your assigned work or notify the lead".to_owned(),
        });
    }
    let request = read_prompt(options.request.as_deref(), options.prompt_file.as_deref())?;
    let request = request.trim_end();
    if options.from_skill {
        let mut words = request.split_whitespace();
        if let (Some("resume"), Some(job), None) = (words.next(), words.next(), words.next())
            && job.bytes().all(|byte| byte.is_ascii_digit())
        {
            return super::master::resume(
                cwd,
                &super::master::ResumeOptions {
                    job: job.to_owned(),
                    store: options.store,
                },
            );
        }
    }
    let cwd = &fs::canonicalize(cwd).map_err(|source| Error::Io {
        path: cwd.to_path_buf(),
        source,
    })?;
    let store = options.store.open(cwd)?;
    // The fitting below never fails, so a halt must be met here, not in it.
    crate::halt::refuse_if_open(&store)?;
    let config = &crate::commands::profile::inherited(cwd, options.config.as_deref())?;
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

    let details = crate::commands::profile::Lead {
        vendor: receiver.vendor.as_str().to_owned(),
        model: receiver.model.clone(),
        effort: receiver.effort.map(|effort| effort.as_str().to_owned()),
        skills: lead.agent.skills,
        session_id: options.session_id.or_else(|| {
            let id = receiver.vendor.vendor().interactive_session_id()?;
            session_id(&id).ok()
        }),
    };
    let details = serde_json::json!(details);
    let job = create_job(cwd, &store, |id, dir| store.claim_job(id, dir, &details))?;
    crate::commands::profile::remember(&job, config)?;
    write(
        &job.join(crate::commands::profile::LEAD_FILE),
        &details.to_string(),
    )?;
    write(&job.join("prompt.md"), request)?;
    let calls = Calls {
        cwd,
        store: &store,
        config,
        job: job.file_name().and_then(|name| name.to_str()),
        generation: None,
        step: crate::commands::decision::step::FIT_REQUEST,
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

fn session_id(text: &str) -> Result<String, String> {
    if text.trim().is_empty() || text.contains(char::is_control) {
        return Err("expected a nonempty session ID on one line".to_owned());
    }
    Ok(text.trim().to_owned())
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
pub(super) fn create_job(
    cwd: &Path,
    store: &crate::store::Store,
    claim: impl Fn(&str, &str) -> Result<bool, Error>,
) -> Result<PathBuf, Error> {
    let jobs = cwd.join(FOLDER).join("jobs");
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| Error::Io { path, source }
    };
    crate::commands::links::check_destination(cwd, &jobs)?;
    crate::config::ensure_folder(&cwd.join(FOLDER)).map_err(io(&cwd.join(FOLDER)))?;
    fs::create_dir_all(&jobs).map_err(io(&jobs))?;
    // Archiving an ignored local folder does not remove the job or its
    // sessions from either store. Never give that number to a new request.
    let recorded = store
        .jobs()?
        .into_iter()
        .filter_map(|job| job.id.parse::<u64>().ok());
    let mut number = fs::read_dir(&jobs)
        .map_err(io(&jobs))?
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u64>().ok())
        .chain(recorded)
        .max()
        .unwrap_or(0);
    // Another job may take a number between the read and the create.
    loop {
        number = number.checked_add(1).ok_or_else(|| Error::NotDone {
            text: "no job numbers remain above the highest recorded job".to_owned(),
        })?;
        let name = number.to_string();
        let job = jobs.join(&name);
        match fs::create_dir(&job) {
            Ok(()) => {
                if claim(&name, &job.display().to_string())? {
                    return Ok(job);
                }
                fs::remove_dir(&job).map_err(io(&job))?;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(source) => return Err(Error::Io { path: job, source }),
        }
    }
}

fn write(path: &Path, text: &str) -> Result<(), Error> {
    fs::write(path, format!("{}\n", text.trim_end())).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}
