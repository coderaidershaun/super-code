//! Provides `super-code clean`, the clean-up of a job after its validated commit: one
//! clean-up orchestrator on the job's branch, driven by the table's concerns and the
//! policy, whose changes super-code gates and commits, then the push, the apply and the
//! removal of the job's own worktrees, to
//! support validated work that is also pruned, readable and well commented so that an
//! agent plans the clean-up and a program decides what is kept.

mod apply;
mod ends;
mod gate;
mod keep;
mod orchestrate;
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
use gate::Gate;
pub(in crate::commands) use orchestrate::CLEAN_ORCHESTRATION;
pub(super) use report::{minutes, spend};
pub(super) use runs::{Setting, run_in};

/// Clean up a verified job: one clean-up orchestrator on the job's branch, then push it.
#[derive(clap::Args)]
#[command(
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true,
    after_help = "\
`super-code packets verify` runs this itself after the validated commit; run it alone to
resume a clean-up that was interrupted, or to push again. A step already recorded is not
run again.

super-code starts one clean-up orchestrator (purpose code-clean-orchestration) on
super-code/<N>/merged, with the concerns of config-orchestration.yaml (clean:) and
policy.md. It records its plan (`clean plan`), keeps each change only through `clean keep`,
which runs every must and the limits and commits or discards, and ends each concern with
`clean outcome`. A concern with no outcome is reported as not done. A clean-up never undoes
the validated commit.

At the end the branch is pushed to the remote as super-code/<N>-<7 hex of the base>, never
by force. With no remote, or when the push is refused, the report says so and the branch
stays local. Then its commits are brought onto the branch the person had checked out when
the job started (apply: in config-orchestration.yaml): replayed in a scratch worktree, a
conflict resolved by one gated agent, then fast-forwarded where git can do it without
touching an uncommitted change. When that cannot be done, nothing of the person's is
changed, and running this command again tries once more. Once the result is on that
branch, the job's worktrees and local branches are removed, and this command shows the
last report again. The message starts with everything not done."
)]
pub struct CleanOptions {
    /// The job number, the name of its folder under .super-code/jobs/
    #[arg(required = true)]
    job: Option<String>,

    /// The config to read the purposes from [default: default]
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
        /// The concerns the plan applies, comma-separated; each other one is not applicable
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
    pub(in super::super) const KEEP: i64 = 100;
    pub(in super::super) const CONCERN: i64 = 1000;
    pub(in super::super) const PUSH: i64 = 9000;
    pub(in super::super) const APPLY: i64 = 9001;
    pub(in super::super) const REMOVE: i64 = 9002;
}

/// # Errors
/// The errors of [`clean`], of the orchestrator's commands, and of stdout.
pub fn run(cwd: &Path, options: &CleanOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let config = &crate::commands::profile::inherited(options.config.as_deref());
    let Some(action) = &options.action else {
        let place = JobPlace::of(cwd, options.job.as_deref().unwrap_or_default())?;
        let config = crate::commands::profile::selected(&place.dir, options.config.as_deref())?;
        let cleaned = clean(&place, &store, &config)?;
        return print_to_stdout(&(cleaned.undone + &cleaned.report));
    };
    let (Action::Plan { job, .. } | Action::Keep { job, .. } | Action::Outcome { job, .. }) =
        action;
    // The orchestrator works in the job's worktree: the store knows the
    // job's folder, .super-code/jobs/<N> in the project.
    let dir = store.job(job)?.map(|record| PathBuf::from(record.dir));
    let project = dir.as_deref().and_then(|dir| dir.ancestors().nth(3));
    let place = JobPlace::of(project.unwrap_or(cwd), job)?;
    let cleanup = Cleanup::open(&place, &store, config)?;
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
    /// The clean-up of a job with a validated commit and its merged worktree.
    ///
    /// # Errors
    /// [`Error::Job`] before the validated commit; the halts `worktree-failed`
    /// and `config-orchestration-invalid`; and the errors of the store.
    fn open(place: &'a JobPlace, store: &'a Store, config: &'a str) -> Result<Cleanup<'a>, Error> {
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
        let gate = Gate::of(store, &packets_of(place, store)?, &base)?;
        let folder = place.dir.join("clean");
        fs::create_dir_all(&folder).map_err(|source| Error::Io {
            path: folder.clone(),
            source,
        })?;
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
/// `clean-run-failed`, `check-cannot-run` and `config-orchestration-invalid`;
/// and the errors of the store.
pub(super) fn clean(place: &JobPlace, store: &Store, config: &str) -> Result<Cleaned, Error> {
    halt::refuse_if_open(store)?;
    let report_file = place.dir.join(REPORT_FILE);
    if removed(store, &place.job)?
        && let Ok(report) = fs::read_to_string(&report_file)
    {
        // The job's branch and worktree are gone, so its last report is shown as it was.
        let (undone, replayed) = (String::new(), ends::Replayed::none());
        return Ok(Cleaned {
            undone,
            report,
            replayed,
        });
    }
    let cleanup = Cleanup::open(place, store, config)?;
    let recorded = store.clean_steps(&place.job)?;
    let apply = checked_table(&place.project, store)?.apply;
    store.set_job(&place.job, JobField::Status, &"cleaning")?;
    let done = |name: &str| {
        recorded.iter().any(|step| {
            step.step == name && !["not_pushed", "not_applied"].contains(&step.status.as_str())
        })
    };
    if !done("orchestrate") {
        let ran = orchestrate::orchestrate(&cleanup)?;
        cleanup.record("orchestrate", position::ORCHESTRATE, None, &ran)?;
    }
    if !done("push") {
        cleanup.record("push", position::PUSH, None, &ends::push(&cleanup)?)?;
    }
    if !done("apply") {
        cleanup.record(
            "apply",
            position::APPLY,
            None,
            &apply_step(&cleanup, apply)?,
        )?;
    }
    // What the result shows as not done is read from the job's branch, so before it goes.
    let in_the_result = undone::in_the_result(&cleanup);
    cleanup.record("remove", position::REMOVE, None, &ends::remove(&cleanup)?)?;
    store.set_job(&place.job, JobField::Status, &"finished")?;
    let undone = undone::section(&cleanup, in_the_result)?;
    let mut report = report::report(&cleanup)?;
    let replayed = match removed(store, &place.job)? {
        true => ends::Replayed::of(&cleanup),
        false => ends::Replayed::none(),
    };
    if replayed.is_removed() {
        // The pushed branch keeps the job's own commits, so its line keeps their names.
        let lines = report
            .split_inclusive('\n')
            .map(|line| match line.starts_with("Pushed: ") {
                true => line.to_owned(),
                false => replayed.named(line),
            });
        report = lines.collect();
    }
    let saved = format!("{undone}{report}");
    fs::write(&report_file, saved).map_err(|source| Error::Io {
        path: report_file,
        source,
    })?;
    Ok(Cleaned {
        undone,
        report,
        replayed,
    })
}

/// What a command is told once the job's worktrees are gone.
const FINISHED: &str = "it is finished: its result is on your branch, and its worktrees and \
                        branches were removed";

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
}

/// The apply step, or the note that the table keeps the result on the job's branch.
fn apply_step(cleanup: &Cleanup<'_>, switch: Apply) -> Result<Done, Error> {
    match switch {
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
