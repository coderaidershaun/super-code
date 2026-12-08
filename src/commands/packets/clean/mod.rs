//! Provides `super-code clean`, the clean-up of a job after its validated commit: a
//! fixed pipeline of freehand lens agents that super-code runs, gates and commits one
//! after another, then the push of the job's branch, to support validated work that is
//! also pruned, readable and well commented so that no agent decides whether the
//! clean-up runs or whether its work is kept.

mod apply;
mod audit;
mod gate;
mod kept;
mod lens;
mod prompts;
mod record;
mod report;
mod runs;
mod testing;
mod undone;

use std::fs;
use std::path::PathBuf;

use super::super::orchestration::checked_table;
use super::super::stdout::print_to_stdout;
use super::super::store_options::StoreOptions;
use super::merge::{started, worktree_failed};
use super::{JobPlace, job_error, packets_of};
use crate::config::orchestration::{Apply, Clean};
use crate::error::Error;
use crate::halt;
use crate::packets::git::{self, GitError};
use crate::packets::scope::{self, JobChange};
use crate::store::{JobField, NewCleanStep, Store};
use gate::Gate;
use lens::{Lens, Openings};
use record::Done;

/// Clean up a verified job: one lens agent after another on the job's branch, then push it.
#[derive(clap::Args)]
#[command(after_help = "\
`super-code packets verify` runs this itself after the validated commit; run it alone to
resume a clean-up that was interrupted, or to push again. A step already recorded is not
run again.

The lenses and their order are in config-orchestration.yaml (clean:), and each lens's
vendor, model and skills are its purpose's. Each lens may change only the files the job
changed. After each one, super-code runs every gating command check: when they pass, the
lens's work is committed on super-code/<N>/merged; when one fails, the lens is resumed
once with the failure, then its work is discarded. A clean-up never undoes the validated
commit.

Every finding of the audit goes to one fix run, which fixes each or leaves it with a
reason, and is gated like a lens.

At the end the branch is pushed to the remote as super-code/<N>-<7 hex of the base>, never
by force. With no remote, or when the push is refused, the report says so and the branch
stays local. Then
its commits are brought onto the branch the person had checked out when the job started
(apply: in config-orchestration.yaml): replayed in a scratch worktree, a conflict resolved
by one gated agent, then fast-forwarded where git can do it without touching an
uncommitted change. When that cannot be done, nothing of the person's is changed, and
running this command again tries once more. The message starts with everything not done.")]
pub struct CleanOptions {
    /// The job number, the name of its folder under .super-code/jobs/
    job: String,

    /// The config to read the purposes from [default: default]
    #[arg(long, value_name = "NAME")]
    config: Option<String>,

    #[command(flatten)]
    store: StoreOptions,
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
    settings: Clean,
    /// The patterns of new files never committed.
    never: Vec<String>,
    /// The job's folder for the clean-up's prompts, logs and answers.
    folder: PathBuf,
}

/// One step of the pipeline.
enum Step {
    Writer { lens: String, purpose: String },
    Architecture { purpose: String },
    Audit { purpose: String },
    Fix { purpose: String },
    Push,
    Apply,
}

/// # Errors
/// The errors of [`clean`] and of stdout.
pub fn run(cwd: &std::path::Path, options: &CleanOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    let place = JobPlace::of(cwd, &options.job)?;
    let config = options
        .config
        .as_deref()
        .unwrap_or(crate::config::DEFAULT_NAME);
    let cleaned = clean(&place, &store, config)?;
    print_to_stdout(&(cleaned.undone + &cleaned.report))
}

/// The steps for a change of `lines` changed lines, by the table's clean-up.
fn steps(settings: &Clean, lines: u64) -> Vec<(String, Step)> {
    let mut steps = Vec::new();
    if lines < settings.small_below {
        steps.push((
            "small".to_owned(),
            Step::Writer {
                lens: "small".to_owned(),
                purpose: settings.small.clone(),
            },
        ));
    } else {
        for lens in &settings.lenses {
            let purpose = lens.purpose.clone();
            let step = match lens.lens.as_str() {
                "architecture" => Step::Architecture { purpose },
                name => Step::Writer {
                    lens: name.to_owned(),
                    purpose,
                },
            };
            steps.push((lens.lens.clone(), step));
        }
        if let Some(audit) = &settings.audit {
            let purpose = audit.purpose.clone();
            steps.push(("audit".to_owned(), Step::Audit { purpose }));
            let purpose = audit.fix.clone();
            steps.push(("audit-fix".to_owned(), Step::Fix { purpose }));
        }
    }
    steps.push(("push".to_owned(), Step::Push));
    steps.push(("apply".to_owned(), Step::Apply));
    steps
}

/// Runs every step not yet recorded, and returns the report.
///
/// # Errors
/// [`Error::Job`] before the validated commit; the halts `worktree-failed`,
/// `clean-run-failed`, `check-cannot-run` and `config-orchestration-invalid`;
/// and the errors of the store.
pub(super) fn clean(place: &JobPlace, store: &Store, config: &str) -> Result<Cleaned, Error> {
    halt::refuse_if_open(store)?;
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
    let settings = table.clean()?;
    let never = table.never();
    let base = job.base.clone().unwrap_or_default();
    let change = scope::job_change(&tree, &base, &validated).map_err(failed)?;
    let gate = Gate::of(store, &packets_of(place, store)?, &base)?;
    let folder = place.dir.join("clean");
    fs::create_dir_all(&folder).map_err(|source| Error::Io {
        path: folder.clone(),
        source,
    })?;
    let cleanup = Cleanup {
        place,
        store,
        config,
        tree,
        top,
        base,
        validated,
        change,
        gate,
        settings,
        never,
        folder,
    };
    store.set_job(&place.job, JobField::Status, &"cleaning")?;
    let recorded = store.clean_steps(&place.job)?;
    let steps = steps(&cleanup.settings, cleanup.change.lines);
    for (position, (name, step)) in steps.iter().enumerate() {
        let earlier = recorded.iter().find(|done| &done.step == name);
        if earlier
            .is_some_and(|done| !["not_pushed", "not_applied"].contains(&done.status.as_str()))
        {
            continue;
        }
        // A writer after the tests lens may change a test, never remove one.
        let after_tests = steps[..position].iter().any(|(name, _)| name == "tests");
        let (purpose, done) = match step {
            Step::Writer { lens, purpose } => {
                let record = lens::record_path(&cleanup, name);
                let tests = lens == "tests";
                let prompt = match tests {
                    true => prompts::tests(&cleanup, &record, &testing::protected(&cleanup)),
                    false => prompts::writer(&cleanup, lens, &record),
                };
                let lens = Lens {
                    step: name,
                    purpose,
                    prompt,
                    moves: lens == "ergonomics",
                    architecture: false,
                    tests,
                    keeps_tests: after_tests,
                    openings: match lens.as_str() {
                        "commenting" | "small" => Openings::Job,
                        _ => Openings::None,
                    },
                };
                (Some(purpose), lens::writer(&cleanup, &lens)?)
            }
            Step::Architecture { purpose } => {
                let record = lens::record_path(&cleanup, name);
                let brief = cleanup.folder.join(lens::BRIEF_FILE);
                let lens = Lens {
                    step: name,
                    purpose,
                    prompt: prompts::architecture(&cleanup, &record, &brief),
                    moves: true,
                    architecture: true,
                    tests: false,
                    keeps_tests: after_tests,
                    openings: Openings::None,
                };
                (Some(purpose), lens::writer(&cleanup, &lens)?)
            }
            Step::Audit { purpose } => (Some(purpose), audit::audit(&cleanup, purpose)?),
            Step::Fix { purpose } => {
                let findings = audit::listed(&cleanup);
                if findings.is_empty() {
                    continue;
                }
                let record = lens::record_path(&cleanup, name);
                let lens = Lens {
                    step: name,
                    purpose,
                    prompt: prompts::fix(&cleanup, &findings, &record),
                    moves: false,
                    architecture: false,
                    tests: false,
                    keeps_tests: after_tests,
                    openings: Openings::Changed,
                };
                (Some(purpose), lens::writer(&cleanup, &lens)?)
            }
            Step::Push => (None, push(&cleanup)?),
            Step::Apply => (None, apply_step(&cleanup, table.apply)?),
        };
        store.set_clean_step(&NewCleanStep {
            job: &place.job,
            step: name,
            position: i64::try_from(position).unwrap_or(i64::MAX),
            status: done.status,
            purpose: purpose.map(String::as_str),
            runs: &done.runs,
            commit_hash: done.commit.as_deref(),
            detail: &done.detail,
        })?;
    }
    store.set_job(&place.job, JobField::Status, &"finished")?;
    Ok(Cleaned {
        undone: undone::section(&cleanup)?,
        report: report::report(&cleanup)?,
    })
}

/// What a clean-up prints: the things not done, which come first in the
/// final message, and the report of each step.
pub(super) struct Cleaned {
    pub(super) undone: String,
    pub(super) report: String,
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

/// Pushes the job's branch to the remote, never by force. No remote and a
/// refused push are reported, not halted: the work is safe on its local branch.
fn push(cleanup: &Cleanup<'_>) -> Result<Done, Error> {
    let job = &cleanup.place.job;
    let local = format!("super-code/{job}/merged");
    // A piece of the base keeps two clones of one remote from pushing the
    // same name for their own job N.
    let base = &cleanup.base[..cleanup.base.len().min(7)];
    let remote_branch = format!("super-code/{job}-{base}");
    let hash = git::git(&cleanup.top, &["rev-parse", &local])
        .map_err(|error| worktree_failed(cleanup.store, &error))?;
    let short = &hash[..hash.len().min(10)];
    let Some(remote) = git::push_remote(&cleanup.top) else {
        return Ok(Done {
            status: "not_pushed",
            runs: Vec::new(),
            commit: None,
            detail: format!(
                "Not pushed: the repository has no remote. The work is on the local branch \
                 {local}, at {short}."
            ),
        });
    };
    let (status, detail) = match git::push(&cleanup.top, &remote, &local, &remote_branch) {
        Ok(()) => (
            "pushed",
            format!("Pushed: {local} to {remote} as {remote_branch}, at {short}."),
        ),
        Err(said) => (
            "not_pushed",
            format!(
                "Not pushed to {remote}: {said}. The work is on the local branch {local}, at \
                 {short}; run `super-code clean {job}` to try the push again."
            ),
        ),
    };
    Ok(Done {
        status,
        runs: Vec::new(),
        commit: Some(hash),
        detail,
    })
}
