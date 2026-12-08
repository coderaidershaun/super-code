//! Provides the limits `run` holds for every agent an orchestrator starts — the most
//! skills one agent gets, and the most runs a clean-up may start — to support limits
//! held by program so that an orchestrator's judgement works inside numbers it cannot move.

use std::path::{Path, PathBuf};

use super::CLEAN_ORCHESTRATION;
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
    let recent = store.runs(None, None, 500)?;
    let Some(orchestrator) = clean_up_above(&recent, caller) else {
        return Ok(());
    };
    let started = recent
        .iter()
        .filter(|record| {
            record.run != orchestrator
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
