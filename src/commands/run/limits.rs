//! Provides the limits `run` holds for every agent an orchestrator starts — the most
//! skills one agent gets, the most runs a clean-up may start, nothing for an ended
//! packet and one writer to a folder — to support limits
//! held by program so that an orchestrator's judgement works inside numbers it cannot move.

use std::path::{Path, PathBuf};

use super::{CLEAN_ORCHESTRATION, ORCHESTRATION, Plan};
use crate::config::orchestration::Table;
use crate::error::Error;
use crate::halt;
use crate::store::{RunRecord, Store};

/// The project's table, or the built-in one where it cannot be read.
fn table(cwd: &Path) -> Result<Table, Error> {
    Ok(Table::load(cwd).or_else(|_| Table::built_in())?)
}

/// Refuses more skills on `--skills` than the table allows one agent; a
/// purpose's own skills are the owner's choice and are not counted.
///
/// # Errors
/// [`Error::CheckRefused`], and the error of the built-in table.
pub(super) fn refuse_too_many_skills(cwd: &Path, skills: Option<&[String]>) -> Result<(), Error> {
    let given = skills.map_or(0, <[String]>::len);
    let most = table(cwd)?.skills_max();
    if given <= most {
        return Ok(());
    }
    Err(Error::CheckRefused {
        reason: format!(
            "--skills names {given} skills; at most {most} (skills_max of config-orchestration.yaml)"
        ),
    })
}

/// Refuses a run below a clean-up orchestrator once the runs below it reach
/// `clean.max_runs`.
///
/// # Errors
/// [`Error::CheckRefused`], and the errors of the store.
pub(super) fn refuse_past_the_clean_up_cap(cwd: &Path, store: &Store) -> Result<(), Error> {
    let Some(caller) = halt::calling_run() else {
        return Ok(());
    };
    let recent = store.runs(None, 500)?;
    let Some(orchestrator) = clean_up_above(&recent, caller) else {
        return Ok(());
    };
    let started = recent
        .iter()
        .filter(|record| {
            record.run != orchestrator
                && record.step.as_deref() != Some(crate::commands::decision::step::FIT_PROMPT)
                && record
                    .parent
                    .and_then(|parent| clean_up_above(&recent, parent))
                    == Some(orchestrator)
        })
        .count();
    // The project's table: the worktree holds the table as the job's base
    // committed it. The store knows the job's folder, .super-code/jobs/<N>.
    let job = recent
        .iter()
        .find(|record| record.run == orchestrator)
        .and_then(|record| record.job.clone());
    let dir = match job {
        Some(job) => store.job(&job)?.map(|record| PathBuf::from(record.dir)),
        None => None,
    };
    let project = dir.as_deref().and_then(|dir| dir.ancestors().nth(3));
    let most = table(project.unwrap_or(cwd))?.clean().max_runs;
    if started < most {
        return Ok(());
    }
    Err(Error::CheckRefused {
        reason: format!(
            "the clean-up has started {started} runs, the most clean.max_runs allows; end the \
             concerns left as not done"
        ),
    })
}

/// The clean-up orchestrator `run` is, or runs below, among `recent`.
fn clean_up_above(recent: &[RunRecord], run: i64) -> Option<i64> {
    let mut at = Some(run);
    while let Some(id) = at {
        let record = recent.iter().find(|record| record.run == id)?;
        if record.purpose == CLEAN_ORCHESTRATION {
            return Some(id);
        }
        at = record.parent;
    }
    None
}

/// A packet whose must is blocked, or whose request was stopped, starts
/// nothing; and a folder of a packet holds one writer at a time.
pub(super) fn refuse_if_packet_ended(store: &Store, plan: &Plan) -> Result<(), Error> {
    let Some(dir) = &plan.packet else {
        return Ok(());
    };
    let Some(packet) = store.packet_by_dir(dir)? else {
        return Ok(());
    };
    if matches!(
        packet.status.as_str(),
        "blocked" | "stopped" | "done" | "done_with_shortfalls"
    ) {
        return Err(Error::CheckRefused {
            reason: format!(
                "packet {} of job {} is {}; it starts nothing more",
                packet.id, packet.job, packet.status
            ),
        });
    }
    // The orchestrator only reads its worktree; every other run there writes.
    if plan.purpose == ORCHESTRATION {
        return Ok(());
    }
    store.close_abandoned_runs()?;
    let cwd = plan.cwd.display().to_string();
    let writer = store
        .runs_of_packet(&packet.job, &packet.id)?
        .into_iter()
        .find(|run| run.status == "running" && run.cwd == cwd && run.purpose != ORCHESTRATION);
    match writer {
        None => Ok(()),
        Some(run) => Err(Error::CheckRefused {
            reason: format!(
                "run {} writes in {cwd} already; give each parallel writer its own worktree \
                 with `super-code tree new`",
                run.run
            ),
        }),
    }
}
