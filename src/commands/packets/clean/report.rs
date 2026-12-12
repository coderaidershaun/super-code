//! Provides the report of a job's clean-up, built from the store's records, to support
//! one account for the person of its plan, each change kept or discarded, each concern's
//! outcome and the cost, so that the lead shows it unchanged.

use super::Cleanup;
use crate::error::Error;
use crate::store::RunRecord;

/// `4m32s`.
pub(in crate::commands::packets) fn minutes(ms: i64) -> String {
    let seconds = ms / 1000;
    format!("{}m{:02}s", seconds / 60, seconds % 60)
}

/// What `runs` cost, as `$0.14`; `at least $0.14` when some run gave no cost,
/// as a vendor that reports none or a run that was killed does not; and
/// `cost not reported` when none gave one.
pub(in crate::commands::packets) fn spend(runs: &[RunRecord]) -> String {
    let costs: Vec<f64> = runs.iter().filter_map(|run| run.cost_usd).collect();
    // A sum of no values is -0.0, which would print as $-0.00.
    let known = costs.iter().fold(0.0, |sum, cost| sum + cost);
    match costs.len() {
        0 if !runs.is_empty() => "cost not reported".to_owned(),
        all if all == runs.len() => format!("${known:.2}"),
        _ => format!("at least ${known:.2}"),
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
    let recent = store.runs(None, 500)?;
    let mut ids = vec![run];
    let mut at = 0;
    while let Some(parent) = ids.get(at).copied() {
        ids.extend(
            recent
                .iter()
                .filter(|child| child.parent == Some(parent))
                .map(|child| child.run),
        );
        at += 1;
    }
    Ok(recent
        .into_iter()
        .filter(|child| child.run != run && ids.contains(&child.run))
        .collect())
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
                    runs.extend(below(store, *run)?);
                }
                let line = format!(
                    "orchestrator ({}, {}, {}, {}): {}; it started {} agent run(s)",
                    super::CLEAN_ORCHESTRATION,
                    runs_text(&runs[..runs.len().min(1)]),
                    minutes(wall),
                    spend(&runs),
                    step.detail,
                    runs.len().saturating_sub(1),
                );
                all_runs.extend(runs);
                line
            }
            "plan" => format!("plan: {}", step.detail.replace('\n', " ")),
            "stopped" => step.detail.clone(),
            "push" | "apply" | "remove" => {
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
                match step.detail.is_empty() {
                    true => format!("concern {title}: {}", step.status),
                    false => format!("concern {title}: {}: {}", step.status, step.detail),
                }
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
    text.push_str(&ends);
    text.push_str(&format!(
        "Clean-up: {} and {} over {} run(s).\n",
        minutes(wall),
        spend(&all_runs),
        all_runs.len()
    ));
    Ok(text)
}
