//! Provides the report of a job's clean-up, built from the store's records, to support
//! one account for the person of what each lens did and cost so that the lead shows it
//! unchanged and nothing in it rests on an agent's word.

use super::Cleanup;
use crate::error::Error;
use crate::store::RunRecord;

fn minutes(ms: i64) -> String {
    let seconds = ms / 1000;
    format!("{}m{:02}s", seconds / 60, seconds % 60)
}

fn cost(runs: &[RunRecord]) -> f64 {
    // A sum of no values is -0.0, which would print as $-0.00.
    runs.iter()
        .filter_map(|run| run.cost_usd)
        .fold(0.0, |sum, cost| sum + cost)
}

/// The runs of a step as `run 12 claude/haiku/low` or `runs 12, 13 claude/haiku/low`.
fn runs_text(runs: &[RunRecord]) -> String {
    let Some(first) = runs.first() else {
        return String::new();
    };
    let ids: Vec<String> = runs.iter().map(|run| run.run.to_string()).collect();
    let word = if ids.len() == 1 { "run" } else { "runs" };
    format!(
        "{word} {} {}/{}/{}",
        ids.join(", "),
        first.vendor,
        first.model,
        first.effort
    )
}

/// # Errors
/// The errors of the store.
pub(super) fn report(cleanup: &Cleanup<'_>) -> Result<String, Error> {
    let store = cleanup.store;
    let job = &cleanup.place.job;
    let settings = &cleanup.settings;
    let lines = cleanup.change.lines;
    let short = &cleanup.validated[..cleanup.validated.len().min(10)];
    let mode = if lines < settings.small_below {
        format!(
            "fewer than {}, so one run of {} took the place of the lenses and the audit",
            settings.small_below, settings.small
        )
    } else {
        "so each lens ran".to_owned()
    };
    let mut text = format!(
        "Clean-up of job {job}, from the validated commit {short}: the change has {lines} changed \
         lines, {mode}.\n"
    );
    if cleanup.gate.by_word > 0 {
        text.push_str(&format!(
            "{} must(s) rest on the orchestrators' word; no program checks them again after a \
             lens.\n",
            cleanup.gate.by_word
        ));
    }
    let mut all_runs = Vec::new();
    let mut pushed = String::new();
    let mut applied = String::new();
    for step in store.clean_steps(job)? {
        if step.step == "push" {
            pushed = step.detail;
            continue;
        }
        if step.step == "apply" {
            applied = step.detail;
            continue;
        }
        let runs = step
            .runs
            .iter()
            .map(|run| store.run(Some(*run)))
            .collect::<Result<Vec<RunRecord>, Error>>()?;
        let elapsed: i64 = runs.iter().map(|run| run.elapsed_ms).sum();
        text.push_str(&format!(
            "{} ({}, {}, {}, ${:.2}): {}\n",
            step.step,
            step.purpose.unwrap_or_default(),
            runs_text(&runs),
            minutes(elapsed),
            cost(&runs),
            step.detail,
        ));
        all_runs.extend(runs);
    }
    text.push_str(&pushed);
    text.push('\n');
    if !applied.is_empty() {
        text.push_str(&applied);
        text.push('\n');
    }
    let elapsed: i64 = all_runs.iter().map(|run| run.elapsed_ms).sum();
    text.push_str(&format!(
        "Clean-up: {} and ${:.2} over {} run(s).\n",
        minutes(elapsed),
        cost(&all_runs),
        all_runs.len()
    ));
    Ok(text)
}
