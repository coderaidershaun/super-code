//! Provides the packet workflow, to support parallel jobs so that each orchestrator works
//! against the validation the person confirmed.

pub(super) mod artefacts;
pub(super) mod choice;
pub mod clean;
mod delegation;
mod launch;
mod mend;
mod merge;
mod new;
mod ready;
mod screen;
mod validated;
mod verify;

pub(in crate::commands) use launch::{ATTEMPTS, attempts, settled_status};

use std::fs;
use std::path::{Path, PathBuf};

use super::profile;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::packets::job_dir;
use crate::store::{PacketRecord, Store};

/// Only packets with a final judgement can be merged and verified.
pub(in crate::commands) fn finished(status: &str) -> bool {
    matches!(status, "done" | "done_with_shortfalls")
}

pub(in crate::commands) fn all_finished(packets: &[PacketRecord]) -> bool {
    !packets.is_empty() && packets.iter().all(|packet| finished(&packet.status))
}

/// Give each orchestrator of a job its packet — job, fitted prompt and validation — and start it.
#[derive(clap::Args)]
#[command(after_help = "\
The lead runs these in order: new, then ready, which checks the packets and that the skills
of the orchestrators and tiers can be had, fits each prompt and prints the screen the
person reads; then start, then wait.
With `confirm: person` in config-orchestration.yaml the screen ends with a choice instead,
and start runs only after confirm, given the hash the screen shows, when the person
chooses `Build it`. Either way start refuses files, models or a policy changed since ready.
start prints one JSON line per packet, with its packet, run and tree. An unmet must
stops the request or the affected packet according to loop.on_block. Wait reports why.
Then merge and verify. If a must fails only on the merged tree, an agent tries to fix
it within the configured limits. On success verify commits the work, runs `super-code clean`
and prepares a single local result branch. The default apply: ask removes temporary
worktrees and branches, then asks how to deliver the result. Repeat the person's choice
with `packets finish <N> pr|pr-merge|merge|keep`. Only a PR choice pushes a branch.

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
        /// The config to read the purposes from [default: job or local selection]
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
        /// The config to read the purposes from [default: job or local selection]
        #[arg(long, value_name = "NAME")]
        config: Option<String>,
        /// Reopen a paused packet with its work and history in a new vendor session
        #[arg(long)]
        fresh: bool,
    },
    /// Wait until every orchestrator of the job has ended, or the request stops
    Wait {
        job: String,
        /// Give up after this many seconds
        #[arg(long, value_name = "SECONDS")]
        timeout: Option<u64>,
    },
    /// Permanently stop the job and wait for its agents to exit
    Stop {
        job: String,
        /// Report any remaining runs after this many seconds. A zero checks once.
        #[arg(long, value_name = "SECONDS", default_value_t = 30)]
        timeout: u64,
    },
    /// Merge the branch of every finished orchestrator into one tree, from the base
    Merge {
        job: String,
        /// Go on after the conflicts of the last merge were resolved
        #[arg(long = "continue")]
        resume: bool,
    },
    /// Recheck the merged tree, commit and clean the work, then show delivery options
    Verify {
        job: String,
        /// The config to read the clean-up's purposes from [default: job or local selection]
        #[arg(long, value_name = "NAME")]
        config: Option<String>,
    },
    /// Deliver a prepared result after the person chooses how to finish
    Finish {
        /// The number of the job whose result is ready
        job: String,
        #[arg(value_enum)]
        choice: clean::Delivery,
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
    /// Only one process should prepare, remove or deliver this job at a time.
    /// A file lock on the folder goes away even if the process is killed.
    pub(super) fn lock(&self) -> Result<fs::File, Error> {
        self.try_lock()?.ok_or_else(|| {
            job_error(
                &self.job,
                "cannot lock the job folder while another command is using it",
            )
        })
    }

    /// Hold a slot throughout validation and the gaps between child turns.
    pub(super) fn lock_work(&self, store: &Store) -> Result<fs::File, Error> {
        let lock = self.lock()?;
        store.close_abandoned_runs()?;
        store.require_job_slot(&self.job)?;
        Ok(lock)
    }

    /// A waiter can retry contention. Permission and device errors still
    /// need to reach the lead immediately.
    pub(super) fn try_lock(&self) -> Result<Option<fs::File>, Error> {
        crate::store::place::try_lock_folder(&self.dir)
    }

    /// Jobs have separate folders but share the person's checkout. Keep
    /// its branch stable while taking a base or installing a result.
    pub(super) fn checkout_lock(&self, store: &Store) -> Result<fs::File, Error> {
        use std::time::{Duration, Instant};

        let top = crate::packets::git::main_top(&self.project)
            .map_err(|e| job_error(&self.job, &e.to_string()))?;
        let start = Instant::now();
        loop {
            if let Some(lock) = crate::store::place::try_lock_folder(&top)? {
                crate::halt::refuse_if_open(store)?;
                super::master::allow_job(store, &self.job)?;
                return Ok(lock);
            }
            if start.elapsed() >= Duration::from_secs(3) {
                return Err(job_error(
                    &self.job,
                    "another job is using the checkout. Retry this command after it finishes",
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// # Errors
    /// [`Error::Job`] when the folder does not exist, [`Error::Io`] when the
    /// project folder cannot be found.
    pub(super) fn of(cwd: &Path, job: &str) -> Result<JobPlace, Error> {
        if job.is_empty() || !job.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(job_error(job, "expected a job number"));
        }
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
    let job = match &options.action {
        Action::New { job }
        | Action::Ready { job, .. }
        | Action::Confirm { job, .. }
        | Action::Start { job, .. }
        | Action::Wait { job, .. }
        | Action::Stop { job, .. }
        | Action::Merge { job, .. }
        | Action::Verify { job, .. }
        | Action::Finish { job, .. }
        | Action::Remove { job, .. }
        | Action::Show { job, .. } => job,
    };
    if !matches!(
        options.action,
        Action::Show { .. } | Action::Wait { .. } | Action::Stop { .. }
    ) {
        super::master::allow_job(&store, job)?;
    }
    authorize(&store, job, &options.action)?;
    match &options.action {
        Action::New { job } => new::run(&JobPlace::of(cwd, job)?, &store),
        Action::Ready { job, config } => {
            let place = JobPlace::of(cwd, job)?;
            // Keep the fitted files, setup and selected profile in one launch.
            let _lock = place.lock_work(&store)?;
            let config = profile::selected(&store, &place.project, &place.dir, config.as_deref())?;
            let result = ready::ready(&place, &store, &config);
            if matches!(result, Ok(()) | Err(Error::Paused { .. })) {
                profile::remember(&place.dir, &config)?;
            }
            result
        }
        Action::Confirm { job, hash, said } => {
            ready::confirm(&JobPlace::of(cwd, job)?, &store, hash, said)
        }
        Action::Start { job, config, fresh } => {
            let place = JobPlace::of(cwd, job)?;
            let config = profile::selected(&store, &place.project, &place.dir, config.as_deref())?;
            launch::start(&place, &store, &config, *fresh)
        }
        Action::Wait { job, timeout } => launch::wait(&JobPlace::of(cwd, job)?, &store, *timeout),
        Action::Stop { job, timeout } => launch::stop(&JobPlace::of(cwd, job)?, &store, *timeout),
        Action::Merge { job, resume } => merge::merge(&JobPlace::of(cwd, job)?, &store, *resume),
        Action::Verify { job, config } => {
            let place = JobPlace::of(cwd, job)?;
            let config = profile::selected(&store, &place.project, &place.dir, config.as_deref())?;
            verify::verify(&place, &store, &config)
        }
        Action::Finish { job, choice } => clean::finish(&JobPlace::of(cwd, job)?, &store, *choice),
        Action::Remove { job, force } => merge::remove(&JobPlace::of(cwd, job)?, &store, *force),
        Action::Show { job, all } => screen::show(&JobPlace::of(cwd, job)?, &store, *all),
    }
}

/// A lead owns one job through verification. Only the person at the
/// master may confirm, abandon, remove or deliver the result.
fn authorize(store: &Store, job: &str, action: &Action) -> Result<(), Error> {
    let Some(caller) = crate::halt::calling_run() else {
        return Ok(());
    };
    let run = store.run(Some(caller))?;
    let managed =
        store.master_for_job(job)?.is_some() || run.step.as_deref() == Some(super::run::PLAN);
    if !managed {
        return Ok(());
    }
    if run.job.as_deref() == Some(job) && matches!(action, Action::Show { .. }) {
        return Ok(());
    }
    if matches!(
        action,
        Action::Confirm { .. }
            | Action::Stop { .. }
            | Action::Finish { .. }
            | Action::Remove { .. }
    ) {
        return Err(job_error(
            job,
            "only the interactive master can make that decision",
        ));
    }
    if super::master::caller_leads(store, job)? {
        return Ok(());
    }
    Err(job_error(
        job,
        "only the interactive master or this job's code-lead can control this job",
    ))
}

/// Older stores could record a packet before its job's confirmation.
pub(super) fn require_confirmation(store: &Store, packet: &PacketRecord) -> Result<(), Error> {
    if packet.status == "confirmed"
        && store
            .job(&packet.job)?
            .is_none_or(|job| job.confirmed_hash.is_none() || job.status == "written")
    {
        return Err(job_error(
            &packet.job,
            &format!(
                "confirmation is incomplete. Run `super-code packets ready {}` again",
                packet.job
            ),
        ));
    }
    Ok(())
}

/// Parse exactly the bytes whose digest the lead confirmed. Every phase
/// uses this guard before executing commands supplied by a packet.
pub(super) fn confirmed_validation(
    store: &Store,
    packet: &crate::store::PacketRecord,
) -> Result<crate::packets::validation::Validation, Error> {
    use crate::halt;
    let path = Path::new(&packet.dir).join(crate::packets::VALIDATION_FILE);
    let data = fs::read(&path).map_err(|error| {
        halt::raise(
            store,
            "packet-missing",
            &format!("{} is gone or unreadable: {error}", path.display()),
        )
    })?;
    let Some(expected) = &packet.validation_hash else {
        return Err(Error::CheckRefused {
            reason: format!(
                "packet {} of job {} is not ready; the lead runs `super-code packets ready` first",
                packet.id, packet.job
            ),
        });
    };
    if crate::packets::sha256(&data) != *expected {
        let message = format!(
            "{} changed after `packets ready` showed it; the rules changed under the work",
            path.display()
        );
        return Err(halt::raise(store, "validation-changed", &message));
    }
    serde_yaml_ng::from_slice(&data).map_err(|error| {
        halt::raise(
            store,
            "packet-missing",
            &format!("{}: {error}", path.display()),
        )
    })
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
