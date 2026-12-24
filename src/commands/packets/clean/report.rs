//! Provides a cleanup report from stored decisions, to support handoff so that the lead can
//! show outcomes, changes and cost together.

use std::fs;

use super::super::merge::started;
use super::super::{JobPlace, job_error};
use super::{Cleaned, Cleanup, Done, REPORT_FILE, ends, position, prepare, undone};
use crate::commands::run::save_bytes;
use crate::error::Error;
use crate::store::{JobField, RunRecord, Store};

/// `4m32s`.
pub(in crate::commands::packets) fn minutes(ms: i64) -> String {
    let seconds = ms / 1000;
    format!("{}m{:02}s", seconds / 60, seconds % 60)
}

/// A partial zero often comes from a failed startup. Only show a price
/// when every run reported one or the known charges give a meaningful floor.
pub(in crate::commands::packets) fn spend(runs: &[RunRecord]) -> String {
    let mut count = 0;
    let mut known = 0.0;
    for cost in runs.iter().filter_map(|run| run.cost_usd) {
        known += cost;
        count += 1;
    }
    if count == runs.len() {
        format!("${known:.2}")
    } else if count == 0 {
        "cost not reported".to_owned()
    } else {
        let cost = if known > 0.0 {
            format!("at least ${known:.2}")
        } else {
            "cost unknown".into()
        };
        format!("{cost} ({count}/{} runs reported cost)", runs.len())
    }
}

/// The runs of a step as `run 12 claude/haiku/low` or `runs 12, 13 claude/haiku/low`.
fn runs_text(runs: &[RunRecord]) -> String {
    let Some(first) = runs.first() else {
        return String::new();
    };
    let ids: Vec<String> = runs.iter().map(|run| run.run.to_string()).collect();
    let word = if ids.len() == 1 { "run" } else { "runs" };
    format!(
        "{word} {} {}",
        ids.join(", "),
        super::super::super::chosen::ran_text(first)
    )
}

/// Every run below `run`, the runs its agent started and theirs.
pub(super) fn below(store: &crate::store::Store, run: i64) -> Result<Vec<RunRecord>, Error> {
    let Some(job) = store.run(Some(run))?.job else {
        return Ok(Vec::new());
    };
    let sessions = store.sessions(&job)?;
    crate::commands::run::family(&sessions, run)
        .into_iter()
        .filter(|child| child.run != run)
        .map(|child| store.run(Some(child.run)))
        .collect()
}

/// Print each attempt once, even when it covered several concerns.
/// The outcome above identifies which attempt supplied its evidence.
fn inspections(text: &mut String, runs: &[RunRecord]) {
    for run in runs {
        if let Some(names) = run
            .skills_from
            .as_deref()
            .and_then(|s| s.strip_prefix("concern:"))
        {
            let route = super::super::super::chosen::ran_text(run);
            let rules = if run.skills.is_empty() {
                "no assigned skills".to_owned()
            } else {
                format!("inline skills {}", run.skills.join(", "))
            };
            text.push_str(&format!(
                "Inspection {names} · run {} ({route}, {}) · {rules}\n",
                run.run, run.status
            ));
        }
    }
}

/// # Errors
/// The errors of the store.
pub(super) fn report(cleanup: &Cleanup<'_>) -> Result<String, Error> {
    let store = cleanup.store;
    let job = &cleanup.place.job;
    let short = &cleanup.validated[..cleanup.validated.len().min(10)];
    let mut text = format!(
        "Clean-up of job {job}, from the validated commit {short}: the change has {} changed \
         lines.\n",
        cleanup.change.lines
    );
    if cleanup.gate.by_word > 0 {
        text.push_str(&format!(
            "{} must(s) rest on the orchestrators' word; no program checks them again after a \
             change.\n",
            cleanup.gate.by_word
        ));
    }
    text.push_str(&super::super::delegation::report(store, job, false)?);
    let mut all_runs = Vec::new();
    let mut wall = 0;
    let mut ends = String::new();
    let steps = store.clean_steps(job)?;
    let plan = steps
        .iter()
        .find(|s| s.step == "plan")
        .map(|s| s.detail.clone());
    let mut skipped = Vec::new();
    for step in steps {
        let line = match step.step.as_str() {
            "orchestrate" => {
                let mut runs = Vec::new();
                for run in &step.runs {
                    let record = store.run(Some(*run))?;
                    // The agents below it run inside its time.
                    wall += record.elapsed_ms;
                    runs.push(record);
                }
                let owners = runs_text(&runs);
                for run in &step.runs {
                    runs.extend(below(store, *run)?);
                }
                let line = format!(
                    "orchestrator ({}, {}, {}, {}): {}; it started {} agent run(s)",
                    super::CLEAN_ORCHESTRATION,
                    owners,
                    minutes(wall),
                    spend(&runs),
                    step.detail,
                    runs.len().saturating_sub(step.runs.len()),
                );
                all_runs.extend(runs);
                line
            }
            "plan" => format!("plan: {}", step.detail.replace('\n', " ")),
            "stopped" => step.detail.clone(),
            // A previous attempt may have kept the worktrees. Append only
            // this attempt's removal outcome once it is known.
            "remove" | "prepare-error" => continue,
            name if name.starts_with("inspection:") => continue,
            "push" | "apply" => {
                ends.push_str(&step.detail);
                ends.push('\n');
                continue;
            }
            name if name.starts_with("keep-") => format!(
                "{name} ({}): {} {}",
                step.purpose.unwrap_or_default(),
                step.status,
                step.detail
            ),
            name => {
                let title = name.trim_start_matches("concern:");
                // A skipped concern normally stores the entire plan as its
                // reason. Show the plan once, even when many do not apply.
                if step.status == "not-applicable" && plan.as_ref() == Some(&step.detail) {
                    skipped.push(title.to_owned());
                    continue;
                }
                let mut line = format!("concern {title}: {}", step.status);
                if !step.detail.is_empty() {
                    line.push_str(&format!(": {}", step.detail));
                }
                if let [run] = step.runs.as_slice() {
                    line.push_str(&format!(" [run {run}]"));
                }
                line
            }
        };
        text.push_str(&line);
        text.push('\n');
    }
    if !skipped.is_empty() {
        text.push_str(&format!(
            "Not applicable in this plan: {}.\n",
            skipped.join(", ")
        ));
    }
    inspections(&mut text, &all_runs);
    text.push_str(&ends);
    text.push_str(&format!(
        "Clean-up: {} and {} over {} run(s).\n",
        minutes(wall),
        spend(&all_runs),
        all_runs.len()
    ));
    Ok(text)
}

/// Save everything that requires the merged tree before removing it. The
/// removal receipt replaces this draft only once the final report is safe.
pub(super) fn finish(cleanup: &Cleanup<'_>) -> Result<Cleaned, Error> {
    let place = cleanup.place;
    let store = cleanup.store;
    let mut cleaned = Cleaned {
        undone: undone::section(cleanup, undone::in_the_result(cleanup))?,
        report: report(cleanup)?,
        replayed: ends::Replayed::none(),
        prepared: false,
    };
    let outcome = match ends::kept(cleanup)? {
        Some(kept) => kept,
        None => {
            cleaned.replayed = ends::Replayed::of(cleanup);
            cleaned.report = cleaned.replayed.named(&cleaned.report);
            let draft = format!("{}{}", cleaned.undone, cleaned.report);
            prepare::record(place, store, "remove", position::REMOVE, "removing", &draft)?;
            ends::remove(place, store, &cleanup.top)?
        }
    };
    save(place, store, cleaned, outcome)
}

fn save(
    place: &JobPlace,
    store: &Store,
    mut cleaned: Cleaned,
    outcome: Done,
) -> Result<Cleaned, Error> {
    cleaned.report.push_str(&outcome.detail);
    cleaned.report.push('\n');
    let saved = format!("{}{}", cleaned.undone, cleaned.report);
    save_bytes(&place.dir.join(REPORT_FILE), saved.as_bytes())?;
    prepare::record(
        place,
        store,
        "remove",
        position::REMOVE,
        outcome.status,
        &outcome.detail,
    )?;
    store.set_job(&place.job, JobField::Status, &"finished")?;
    Ok(cleaned)
}

/// A retry after removal needs only the draft or the completed report.
/// Never reopen the checkout or apply the commits a second time.
pub(super) fn resume(place: &JobPlace, store: &Store) -> Result<Option<Cleaned>, Error> {
    let steps = store.clean_steps(&place.job)?;
    let Some(step) = steps
        .iter()
        .find(|s| s.step == "remove" && matches!(s.status.as_str(), "removing" | "removed"))
    else {
        return Ok(None);
    };
    let Some(job) = store.job(&place.job)? else {
        return Err(job_error(&place.job, "missing cleanup record"));
    };
    // Older jobs have no mode snapshot. They still need the apply receipt.
    let applied = job
        .apply_mode
        .as_deref()
        .is_none_or(|mode| mode == "commit")
        && steps
            .iter()
            .any(|s| s.step == "apply" && s.status == "applied");
    match job.status.as_str() {
        "cleaning" if applied => {}
        "finished" if step.status == "removed" => {}
        "removed" => return Err(job_error(&place.job, "the job was explicitly removed")),
        "stopped" => return Err(job_error(&place.job, "the job has stopped")),
        _ => return Err(job_error(&place.job, "cannot confirm the applied cleanup")),
    }
    let cleaned = |report| Cleaned {
        undone: String::new(),
        report,
        replayed: ends::Replayed::none(),
        prepared: false,
    };
    if step.status == "removing" {
        let (_, top) = started(place, store)?;
        let outcome = ends::remove(place, store, &top)?;
        return save(place, store, cleaned(step.detail.clone()), outcome).map(Some);
    }
    let path = place.dir.join(REPORT_FILE);
    let report = fs::read_to_string(&path).map_err(|source| Error::Io { path, source })?;
    if job.status == "cleaning" {
        store.set_job(&place.job, JobField::Status, &"finished")?;
    }
    Ok(Some(cleaned(report)))
}
