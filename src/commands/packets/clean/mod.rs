//! Provides checked cleanup and delivery, to support unattended work so that
//! the person chooses how to deliver the result after seeing its checks.

mod apply;
mod delivery;
mod ends;
mod gate;
mod github;
mod keep;
mod orchestrate;
mod prepare;
mod report;
mod runs;
mod testing;
mod undone;

use std::fs;
use std::path::{Path, PathBuf};

use super::super::orchestration::checked_table;
use super::super::stdout::print_to_stdout;
use super::super::store_options::StoreOptions;
use super::merge::{started, worktree_failed};
use super::{JobPlace, job_error, packets_of};
use crate::config::orchestration::{self, Apply};
use crate::error::Error;
use crate::halt;
use crate::packets::git::{self, GitError};
use crate::packets::scope::{self, JobChange};
use crate::store::{JobField, NewCleanStep, Store};
pub(super) use delivery::{Delivery, finish, remove_result};
pub(super) use ends::REPLAY;
use gate::Gate;
pub(in crate::commands) use orchestrate::{
    CLEAN_ORCHESTRATION, assign_inspection, begin_inspection, current_review, inspection,
    require_current_review,
};
pub(super) use report::{minutes, spend};
pub(in crate::commands) use runs::require_worker_slot;
pub(super) use runs::{Setting, run_in};

/// Clean up a verified job and prepare its result for delivery.
#[derive(clap::Args)]
#[command(
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true,
    after_help = "\
`super-code packets verify` runs this itself after the validated commit; run it alone to
resume a clean-up that was interrupted. A step already recorded is not
run again.

The clean-up orchestrator records a plan on super-code/<N>/merged. The project's
clean.required inspections always apply. By default a specialist can inspect ergonomics
and commenting together with `run --tier standard --concern ergonomics,commenting`.
A separate `run --tier standard --concern review` checks the result independently.
Only `clean keep` can commit changes after rechecking each must and the project limits.
Each required `clean outcome` needs a completed inspection and evidence in --reason.

With the default apply: ask, the job's changes are replayed on committed files and
checked again. A first job may use the original local inputs and offer only merge or keep.
Temporary worktrees and branches are removed. One local result branch
remains until the person chooses how to deliver it with `packets finish`.
Only an explicit PR choice pushes. The report starts with anything left undone."
)]
pub struct CleanOptions {
    /// The job number, the name of its folder under .super-code/jobs/
    #[arg(required = true)]
    job: Option<String>,

    /// The config to read the purposes from [default: job or local selection]
    #[arg(long, value_name = "NAME")]
    config: Option<String>,

    #[command(subcommand)]
    action: Option<Action>,

    #[command(flatten)]
    store: StoreOptions,
}

/// The clean-up orchestrator's commands; the job comes from SUPER_CODE_JOB.
#[derive(clap::Subcommand)]
enum Action {
    /// Record the plan: which concerns apply, in what order, and who does them
    Plan {
        plan: String,
        /// Additional concerns to include. The project’s required inspections always apply.
        #[arg(long, value_delimiter = ',', value_name = "CONCERN,..")]
        concerns: Option<Vec<String>>,
        #[arg(long, env = "SUPER_CODE_JOB", hide_env = true)]
        job: String,
    },
    /// Run every must and the limits on the change in the worktree, then commit it or discard it
    Keep {
        /// The concern the change is for
        #[arg(long)]
        concern: String,
        /// What changed, in one plain sentence: the commit's subject; then why, on more lines
        #[arg(long)]
        message: String,
        /// A file outside the job's change that this change may touch; repeat for several
        #[arg(long = "outside", value_name = "PATH")]
        outside: Vec<String>,
        #[arg(long, env = "SUPER_CODE_JOB", hide_env = true)]
        job: String,
    },
    /// End a concern: done, nothing (nothing to do) or not-done, with the reason
    Outcome {
        concern: String,
        #[arg(value_enum)]
        outcome: Outcome,
        #[arg(long, default_value = "")]
        reason: String,
        #[arg(long, env = "SUPER_CODE_JOB", hide_env = true)]
        job: String,
    },
}

#[derive(clap::ValueEnum, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Done,
    Nothing,
    NotDone,
}

impl Outcome {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::Nothing => "nothing",
            Outcome::NotDone => "not-done",
        }
    }
}

/// What every step of one clean-up works with.
pub(super) struct Cleanup<'a> {
    place: &'a JobPlace,
    store: &'a Store,
    config: &'a str,
    /// The merged worktree, on the job's branch.
    tree: PathBuf,
    /// The top of the person's repository.
    top: PathBuf,
    base: String,
    validated: String,
    change: JobChange,
    gate: Gate,
    settings: orchestration::Cleanup,
    apply: Apply,
    /// The patterns of new files never committed.
    never: Vec<String>,
    /// The job's folder for the clean-up's prompts, logs and coverage.
    folder: PathBuf,
}

/// The outcome of one step, as the store records it.
pub(super) struct Done {
    pub(super) status: &'static str,
    pub(super) runs: Vec<i64>,
    pub(super) detail: String,
    /// The lines a change added and removed, for a step that offered one.
    pub(super) lines: Option<(i64, i64)>,
}

impl Done {
    pub(super) fn new(status: &'static str, runs: &[i64], detail: String) -> Done {
        Done {
            status,
            runs: runs.to_vec(),
            detail,
            lines: None,
        }
    }
}

/// Where each kind of step sits in the record, so the report lists them in order.
pub(super) mod position {
    pub(in super::super) const ORCHESTRATE: i64 = 0;
    pub(in super::super) const PLAN: i64 = 1;
    pub(in super::super) const STOPPED: i64 = 2;
    pub(in super::super) const INSPECTION: i64 = 3;
    pub(in super::super) const KEEP: i64 = 100;
    pub(in super::super) const CONCERN: i64 = 1000;
    pub(in super::super) const PREPARE: i64 = 9000;
    pub(in super::super) const APPLY: i64 = 9001;
    pub(in super::super) const REMOVE: i64 = 9002;
    pub(in super::super) const PUSH: i64 = 9003;
    pub(in super::super) const DELIVERY: i64 = 9004;
}

/// # Errors
/// The errors of `clean`, of the orchestrator's commands, and of stdout.
pub fn run(cwd: &Path, options: &CleanOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let config = &crate::commands::profile::inherited(cwd, options.config.as_deref())?;
    let Some(action) = &options.action else {
        let place = JobPlace::of(cwd, options.job.as_deref().unwrap_or_default())?;
        crate::commands::master::allow_job(&store, &place.job)?;
        if crate::halt::calling_run().is_some()
            && store.master_for_job(&place.job)?.is_some()
            && !crate::commands::master::caller_leads(&store, &place.job)?
        {
            return Err(job_error(
                &place.job,
                "only the interactive master or this job's code-lead can resume this cleanup",
            ));
        }
        let lock = place.lock_work(&store)?;
        let config = crate::commands::profile::selected(
            &store,
            &place.project,
            &place.dir,
            options.config.as_deref(),
        )?;
        let cleaned = clean(&place, &store, &config, lock)?;
        return print_to_stdout(&(cleaned.undone + &cleaned.report));
    };
    let (Action::Plan { job, .. } | Action::Keep { job, .. } | Action::Outcome { job, .. }) =
        action;
    crate::commands::master::allow_job(&store, job)?;
    // The orchestrator works in the job's worktree: the store knows the
    // job's folder, .super-code/jobs/<N> in the project.
    let dir = store.job(job)?.map(|record| PathBuf::from(record.dir));
    let project = dir.as_deref().and_then(|dir| dir.ancestors().nth(3));
    let place = JobPlace::of(project.unwrap_or(cwd), job)?;
    let cleanup = Cleanup::open(&place, &store, config, None)?;
    keep::refuse_unless_orchestrator(&cleanup)?;
    let text = match action {
        Action::Plan { plan, concerns, .. } => keep::plan(&cleanup, plan, concerns.as_deref())?,
        Action::Keep {
            concern,
            message,
            outside,
            ..
        } => keep::keep(&cleanup, concern, message, outside)?,
        Action::Outcome {
            concern,
            outcome,
            reason,
            ..
        } => keep::outcome(&cleanup, concern, *outcome, reason)?,
    };
    print_to_stdout(&text)
}

impl<'a> Cleanup<'a> {
    /// Preserve edits outside the scratch checkout before a rejected or
    /// unsubmitted result is removed. Failure leaves that checkout intact.
    fn save_patch(&self, tree: &Path, base: &str, name: &str) -> Result<PathBuf, Error> {
        let failed = |error| super::merge::worktree_failed(self.store, &error);
        let snapshot = git::work_tree(tree).map_err(failed)?;
        let patch = git::git_raw(
            tree,
            &[
                "diff",
                "--binary",
                "--no-ext-diff",
                "--no-textconv",
                base,
                &snapshot,
                "--",
            ],
        )
        .map_err(failed)?;
        let path = self.folder.join(name);
        crate::commands::run::save_bytes(&path, &patch)?;
        Ok(path)
    }

    /// The clean-up of a job with a validated commit and its merged worktree.
    ///
    /// # Errors
    /// [`Error::Job`] before the validated commit; the halts `worktree-failed`
    /// and `config-orchestration-invalid`; and the errors of the store.
    fn open(
        place: &'a JobPlace,
        store: &'a Store,
        config: &'a str,
        job_lock: Option<fs::File>,
    ) -> Result<Cleanup<'a>, Error> {
        let (job, top) = started(place, store)?;
        let Some(validated) = store.validated_commit(&place.job)? else {
            return Err(job_error(
                &place.job,
                &format!(
                    "it has no validated commit; run `super-code packets verify {}` first",
                    place.job
                ),
            ));
        };
        if removed(store, &place.job)? {
            return Err(job_error(&place.job, FINISHED));
        }
        let failed = |error: GitError| worktree_failed(store, &error);
        let tree = job
            .merged_tree
            .clone()
            .map(PathBuf::from)
            .unwrap_or_default();
        super::artefacts::require(place, &top, &tree, "merged")?;
        let holds_it = git::git(&tree, &["merge-base", "--is-ancestor", &validated, "HEAD"]);
        if !tree.is_dir() || holds_it.is_err() {
            let message = format!(
                "the merged worktree {} is gone or no longer holds the validated commit {validated}",
                tree.display()
            );
            return Err(halt::raise(store, "worktree-failed", &message));
        }
        let table = checked_table(&place.project, store)?;
        let base = job.base.clone().unwrap_or_default();
        let change = scope::job_change(&tree, &base, &validated).map_err(failed)?;
        let folder = place.dir.join("clean");
        fs::create_dir_all(&folder).map_err(|source| Error::Io {
            path: folder.clone(),
            source,
        })?;
        let lock = match job_lock {
            Some(lock) => lock,
            None => crate::commands::run::Checkpoint::lock(&folder)?,
        };
        let gate = Gate::of(store, &packets_of(place, store)?, &base, lock)?;
        Ok(Cleanup {
            place,
            store,
            config,
            tree,
            top,
            base,
            validated,
            change,
            gate,
            settings: table.clean(),
            apply: match job.apply_mode {
                // A job prepared by an earlier version has no snapshot.
                None => table.apply,
                Some(mode) => serde_json::from_value(mode.into())
                    .map_err(|_| job_error(&place.job, "the recorded delivery mode is invalid"))?,
            },
            never: table.never(),
            folder,
        })
    }

    /// Records one step of the clean-up.
    pub(super) fn record(
        &self,
        step: &str,
        position: i64,
        concern: Option<&str>,
        done: &Done,
    ) -> Result<(), Error> {
        self.store.set_clean_step(&NewCleanStep {
            job: &self.place.job,
            step,
            position,
            status: done.status,
            purpose: concern,
            runs: &done.runs,
            detail: &done.detail,
            added: done.lines.map(|(added, _)| added),
            removed: done.lines.map(|(_, removed)| removed),
        })
    }
}

/// Runs every step not yet recorded, and returns the report.
///
/// # Errors
/// [`Error::Job`] before the validated commit; the halts `worktree-failed`,
/// `clean-run-failed` and `config-orchestration-invalid`, or [`Error::CheckLaunch`],
/// and the errors of the store.
pub(super) fn clean(
    place: &JobPlace,
    store: &Store,
    config: &str,
    lock: fs::File,
) -> Result<Cleaned, Error> {
    halt::refuse_if_open(store)?;
    crate::commands::master::allow_job(store, &place.job)?;
    runs::drain_previous(place, store)?;
    crate::commands::run::require_idle(store, &place.job)?;
    store.require_job_slot(&place.job)?;
    if let Some(cleaned) = prepare::resume(place, store)? {
        return Ok(cleaned);
    }
    if let Some(cleaned) = report::resume(place, store)? {
        return Ok(cleaned);
    }
    let cleanup = Cleanup::open(place, store, config, Some(lock))?;
    keep::recover(&cleanup)?;
    let recorded = store.clean_steps(&place.job)?;
    let apply = cleanup.apply;
    store.set_job(&place.job, JobField::Status, &"cleaning")?;
    let done = |name: &str| {
        recorded
            .iter()
            .any(|step| step.step == name && step.status != "not_applied")
    };
    if !done("orchestrate") {
        let ran = orchestrate::orchestrate(&cleanup)?;
        keep::recover(&cleanup)?;
        cleanup.record("orchestrate", position::ORCHESTRATE, None, &ran)?;
    }
    crate::commands::master::allow_job(store, &place.job)?;
    if crate::commands::run::Checkpoint::read(&cleanup.folder)?
        .is_some_and(|pending| pending.name == "orchestrator")
    {
        crate::commands::run::Checkpoint::complete(&cleanup.folder)?;
    }
    prepare::account_for_commits(&cleanup)?;
    if apply == Apply::Ask {
        return prepare::attempt(&cleanup);
    }
    if !done("apply") {
        cleanup.record(
            "apply",
            position::APPLY,
            None,
            &apply_step(&cleanup, apply)?,
        )?;
    }
    ends::Replay::finish(&cleanup)?;
    report::finish(&cleanup)
}

/// What a command is told once the job's worktrees are gone.
const FINISHED: &str = "the job's worktrees have already been removed";

/// Whether the job's worktrees and branches were removed at its end.
fn removed(store: &Store, job: &str) -> Result<bool, Error> {
    let steps = store.clean_steps(job)?;
    Ok((steps.iter()).any(|step| step.step == "remove" && step.status == "removed"))
}

/// The last report of a job's clean-up, in the job's folder: what `clean`
/// prints again once the job's branch and worktrees are gone.
const REPORT_FILE: &str = "clean-report.md";

/// What a clean-up prints: the things not done, which come first in the
/// final message, and the report of each step.
pub(super) struct Cleaned {
    pub(super) undone: String,
    pub(super) report: String,
    /// The job's commits as the person's branch holds them, when the job's own
    /// branch and worktrees were removed.
    pub(super) replayed: ends::Replayed,
    pub(super) prepared: bool,
}

/// The apply step, or the note that the table keeps the result on the job's branch.
fn apply_step(cleanup: &Cleanup<'_>, switch: Apply) -> Result<Done, Error> {
    match switch {
        Apply::Ask => Err(job_error(
            &cleanup.place.job,
            "delivery needs an explicit choice",
        )),
        Apply::Commit => apply::apply(cleanup),
        Apply::Branch => {
            let job = &cleanup.place.job;
            let detail = format!(
                "Not applied: config-orchestration.yaml says `apply: none`, so the result stays \
                 on the branch super-code/{job}/merged."
            );
            Ok(Done::new("left_on_branch", &[], detail))
        }
    }
}
