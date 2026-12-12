//! Provides `super-code packets`, the lead's commands that give each orchestrator
//! its job, prompt and validation and start it, to support validation shown to the
//! person once so that every orchestrator is held to what the screen showed.

pub(super) mod choice;
pub mod clean;
mod mend;
mod merge;
mod new;
mod ready;
mod screen;
pub(super) mod start;
mod validated;
mod verify;
mod wait;

use std::fs;
use std::path::{Path, PathBuf};

use super::profile;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::packets::job_dir;
use crate::store::Store;

/// Give each orchestrator of a job its packet — job, fitted prompt and validation — and start it.
#[derive(clap::Args)]
#[command(after_help = "\
The lead runs these in order: new, then ready, which checks the packets and that the skills
of the orchestrators and tiers can be had, fits each prompt and prints the screen the
person reads; then start, then wait.
With `confirm: person` in config-orchestration.yaml the screen ends with a choice instead,
and start runs only after confirm, given the hash the screen shows, when the person
chooses `Build it`. Either way start refuses files, models or a policy changed since ready.
start prints one JSON line per packet, with its packet, run and tree. A must that
cannot be met stops the whole request (loop.on_block in config-orchestration.yaml); wait
then prints why, for the lead to tell the person. Then merge, then verify: a must that
fails only on the merged tree goes to one agent there, within the table's loop limits;
when all pass, verify commits the validated work, runs the clean-up (`super-code clean`),
pushes the job's branch, and commits the result onto the branch the person started on
(apply: in the table). Its
message lists first everything not done; the lead shows it and asks nothing. Once the
result is on the person's branch, the job's worktrees and local branches are removed;
when it is not, they stay, and remove removes them.

Each orchestrator works in its own worktree, beside the repository in <repo>-super-code/<N>/
(SUPER_CODE_TREES moves it), on the branch super-code/<N>/o<k>, from a snapshot of the
person's working tree that leaves their index and branch untouched.

A packet is a folder .super-code/jobs/<N>/o<k>/ with job.md (the lead's prompt for that
orchestrator), fitted.md (job.md fitted to the orchestrator's model) and validation.yaml (what
correct output looks like; the format is in the comments of the file).")]
pub struct PacketsOptions {
    #[command(subcommand)]
    action: Action,

    #[command(flatten)]
    store: StoreOptions,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Make one packet folder for each orchestrator of the job's orchestrators.txt
    New {
        /// The job number, the name of its folder under .super-code/jobs/
        job: String,
    },
    /// Check every packet, fit its prompt, and print the screen
    Ready {
        job: String,
        /// The config to read the purposes from [default: default]
        #[arg(long, value_name = "NAME")]
        config: Option<String>,
    },
    /// Record the person's yes to the screen whose hash is given (with `confirm: person`)
    Confirm {
        job: String,
        /// The hash the confirmation screen printed
        #[arg(long)]
        hash: String,
        /// The label of the option the person chose; only "Build it" confirms
        #[arg(long)]
        said: String,
    },
    /// Start one orchestrator for each packet of a job made ready, each as a detached run
    Start {
        job: String,
        /// The config to read the purposes from [default: default]
        #[arg(long, value_name = "NAME")]
        config: Option<String>,
    },
    /// Wait until every orchestrator of the job has ended, or the request stops
    Wait {
        job: String,
        /// Give up after this many seconds
        #[arg(long, value_name = "SECONDS")]
        timeout: Option<u64>,
    },
    /// Stop every orchestrator of the job, at the person's word
    Stop { job: String },
    /// Merge the branch of every finished orchestrator into one tree, from the base
    Merge {
        job: String,
        /// Go on after the conflicts of the last merge were resolved
        #[arg(long = "continue")]
        resume: bool,
    },
    /// Run every command check again on the merged tree, commit the validated work, clean it up and push it
    Verify {
        job: String,
        /// The config to read the clean-up's purposes from [default: default]
        #[arg(long, value_name = "NAME")]
        config: Option<String>,
    },
    /// Remove the job's worktrees, local branches and base; refused while its result exists nowhere else
    Remove {
        job: String,
        /// Remove them even when the result was neither applied to your branch nor pushed
        #[arg(long)]
        force: bool,
    },
    /// Print the screen of `ready`, and each check's latest result
    Show {
        job: String,
        /// Also print the negotiables
        #[arg(long)]
        all: bool,
    },
}

/// The job a command works on, in the project the command was started in.
pub(super) struct JobPlace {
    pub(super) project: PathBuf,
    pub(super) job: String,
    pub(super) dir: PathBuf,
}

impl JobPlace {
    /// # Errors
    /// [`Error::Job`] when the folder does not exist, [`Error::Io`] when the
    /// project folder cannot be found.
    pub(super) fn of(cwd: &Path, job: &str) -> Result<JobPlace, Error> {
        let project = fs::canonicalize(cwd).map_err(|source| Error::Io {
            path: cwd.to_path_buf(),
            source,
        })?;
        let dir = job_dir(&project, job);
        if !dir.is_dir() {
            return Err(job_error(
                job,
                &format!(
                    "{} does not exist; `super-code start` makes job folders",
                    dir.display()
                ),
            ));
        }
        Ok(JobPlace {
            project,
            job: job.to_owned(),
            dir,
        })
    }
}

pub(super) fn job_error(job: &str, problem: &str) -> Error {
    Error::Job {
        job: job.to_owned(),
        problem: problem.to_owned(),
    }
}

/// # Errors
/// The errors of each step.
pub fn run(cwd: &Path, options: &PacketsOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    match &options.action {
        Action::New { job } => new::run(&JobPlace::of(cwd, job)?, &store),
        Action::Ready { job, config } => {
            let place = JobPlace::of(cwd, job)?;
            let config = profile::selected(&place.dir, config.as_deref())?;
            ready::ready(&place, &store, &config)?;
            profile::remember(&place.dir, &config)
        }
        Action::Confirm { job, hash, said } => {
            ready::confirm(&JobPlace::of(cwd, job)?, &store, hash, said)
        }
        Action::Start { job, config } => {
            let place = JobPlace::of(cwd, job)?;
            let config = profile::selected(&place.dir, config.as_deref())?;
            start::start(&place, &store, &config)
        }
        Action::Wait { job, timeout } => wait::wait(&JobPlace::of(cwd, job)?, &store, *timeout),
        Action::Stop { job } => wait::stop(&JobPlace::of(cwd, job)?, &store),
        Action::Merge { job, resume } => merge::merge(&JobPlace::of(cwd, job)?, &store, *resume),
        Action::Verify { job, config } => {
            let place = JobPlace::of(cwd, job)?;
            let config = profile::selected(&place.dir, config.as_deref())?;
            verify::verify(&place, &store, &config)
        }
        Action::Remove { job, force } => merge::remove(&JobPlace::of(cwd, job)?, &store, *force),
        Action::Show { job, all } => screen::show(&JobPlace::of(cwd, job)?, &store, *all),
    }
}

/// The packets of a job, or why there are none.
///
/// # Errors
/// [`Error::Job`] when `packets new` has not run for the job.
pub(super) fn packets_of(
    place: &JobPlace,
    store: &Store,
) -> Result<Vec<crate::store::PacketRecord>, Error> {
    let packets = store.packets(&place.job)?;
    if packets.is_empty() {
        return Err(job_error(
            &place.job,
            &format!(
                "it has no packets; run `super-code packets new {}`",
                place.job
            ),
        ));
    }
    Ok(packets)
}
