//! Provides the plain lines of `super-code watch --once`, one per run in progress, to
//! support agents and scripts so that they split every line the same way.

use std::path::Path;

use super::super::fields::identity_fields;
use super::super::fields::{field, list_or_dash, optional_field};
use super::super::halt::halt_line;
use super::super::run::CLEAN_ORCHESTRATION;
use super::view::{OPENED, skills_of};
use crate::error::Error;
use crate::packets::{VALIDATION_FILE, read_validation};
use crate::store::{RunRecord, Store};

/// More runs than this are never in progress at once in one project.
const NEWEST_RUNS: u32 = 500;

/// An open halt first, then one line for each run in progress, oldest first,
/// then one for each stopped request.
///
/// # Errors
/// The errors of the store.
pub fn lines(store: &Store) -> Result<String, Error> {
    store.close_abandoned_runs()?;
    let mut runs = store.runs(Some("running"), NEWEST_RUNS)?;
    runs.reverse();
    // An open halt is the first thing a reader must see: no work goes on.
    let mut lines: String = store
        .halts(false)?
        .iter()
        .map(|halt| format!("HALT {}\n", halt_line(halt)))
        .collect();
    for run in &runs {
        lines.push_str(&(run_line(store, run)? + "\n"));
    }
    for job in store.jobs()? {
        let Some(stop) = &job.stop_reason else {
            continue;
        };
        if job.status != "stopped" {
            continue;
        }
        let stop: serde_json::Value = serde_json::from_str(stop).unwrap_or_default();
        let blocked = match (stop["packet"].as_str(), stop["check"].as_str()) {
            (Some(packet), Some(check)) => format!("{packet}/{check}"),
            _ => "-".to_owned(),
        };
        lines.push_str(&format!(
            "job={} status=stopped blocked={blocked} reason={}\n",
            job.id,
            serde_json::Value::from(stop["reason"].as_str().unwrap_or("-"))
        ));
    }
    Ok(lines)
}

/// The clean-up's plan, and each concern's outcome as `prune:done`.
fn clean_up_fields(store: &Store, job: &str) -> Result<Vec<String>, Error> {
    let steps = store.clean_steps(job)?;
    let plan = steps.iter().find(|step| step.step == "plan");
    let outcomes: Vec<String> = steps
        .iter()
        .filter_map(|step| {
            let title = step.step.strip_prefix("concern:")?;
            Some(format!("{title}:{}", step.status))
        })
        .collect();
    Ok(vec![
        optional_field("plan", plan.map(|step| &step.detail)),
        format!("concerns={}", list_or_dash(&outcomes)),
    ])
}

/// The job, packet, pattern and its additions, checks passed and round of a run that works
/// for a packet; the last three only for the packet's orchestrator. A run
/// with a job and no packet, such as a decision or the clean-up, has its job.
fn packet_fields(store: &Store, run: &RunRecord) -> Result<Vec<String>, Error> {
    let job_only = || run.job.iter().map(|job| field("job", job)).collect();
    let (Some(job), Some(id)) = (&run.job, &run.packet) else {
        let mut fields: Vec<String> = job_only();
        if let (Some(job), CLEAN_ORCHESTRATION) = (&run.job, run.purpose.as_str()) {
            fields.extend(clean_up_fields(store, job)?);
        }
        return Ok(fields);
    };
    let Some(packet) = store
        .packets(job)?
        .into_iter()
        .find(|packet| packet.id == *id)
    else {
        return Ok(job_only());
    };
    let mut fields = vec![
        format!("job={}", packet.job),
        format!("packet={}", packet.id),
    ];
    if packet.run_id != Some(run.run) {
        return Ok(fields);
    }
    let pattern = packet
        .decision
        .as_ref()
        .and_then(|decision| decision["pattern"]["pattern"].as_str().map(str::to_owned));
    fields.push(format!("pattern={}", pattern.as_deref().unwrap_or("-")));
    let adds = packet
        .decision
        .as_ref()
        .map(super::super::orchestration::adds_of)
        .unwrap_or_default();
    fields.push(format!(
        "adds={}",
        if adds.is_empty() {
            "-".to_owned()
        } else {
            adds.join(",")
        }
    ));
    let records = store.checks(&packet.job, &packet.id)?;
    let validation = read_validation(&Path::new(&packet.dir).join(VALIDATION_FILE)).ok();
    if let Some(validation) = validation {
        let passed = |checks: &[crate::packets::validation::Check]| {
            let ids: Vec<&String> = checks.iter().map(|check| &check.id).collect();
            let latest = ids.iter().filter(|id| {
                records
                    .iter()
                    .rev()
                    .find(|record| &&record.check_id == *id)
                    .is_some_and(|record| record.result == "pass")
            });
            format!("{}/{}", latest.count(), ids.len())
        };
        fields.push(format!("musts={}", passed(&validation.must)));
        fields.push(format!("negotiables={}", passed(&validation.negotiable)));
    }
    let round = records
        .iter()
        .map(|record| record.counted)
        .max()
        .unwrap_or(0);
    fields.push(format!("round={round}"));
    Ok(fields)
}

/// Each given skill, with the mark of the screen in front of one it opened.
fn marked_skills(run: &RunRecord) -> Vec<String> {
    skills_of(run)
        .into_iter()
        .map(|(name, opened)| match opened {
            true => format!("{OPENED}{name}"),
            false => name,
        })
        .collect()
}

/// What the agent is for first, then where it sits, then what it spent so far:
/// `tokens_from=turns` while the counts are a tally of its model calls.
fn run_line(store: &Store, run: &RunRecord) -> Result<String, Error> {
    let elapsed_s = run.elapsed_ms / 1000;
    let mut fields = vec![identity_fields(run)];
    fields.extend(packet_fields(store, run)?);
    fields.extend([
        format!("elapsed_s={elapsed_s}"),
        optional_field("parent", run.parent.as_ref()),
        field("skills", &list_or_dash(&marked_skills(run))),
        optional_field("tokens_from", run.tokens_from.as_ref()),
        optional_field("tokens_input", run.tokens_input.as_ref()),
        optional_field("tokens_output", run.tokens_output.as_ref()),
        optional_field("cost_usd", run.cost_usd.as_ref()),
    ]);
    // The marks of the tree, where a run has them: its role, the run it
    // resumes, and the round of a step-up it took.
    if let Some(role) = &run.role {
        fields.push(field("role", role));
    }
    if let Some(earlier) = run.resumed_from {
        fields.push(format!("resumed_from={earlier}"));
    }
    if let (Some(job), Some(packet)) = (&run.job, &run.packet) {
        let took = store
            .step_ups(job, packet)?
            .into_iter()
            .find(|step_up| step_up.taken_by == Some(run.run));
        if let Some(step_up) = took {
            let round = step_up
                .round
                .map_or_else(|| "-".to_owned(), |round| round.to_string());
            fields.push(format!("step_up_round={round}"));
            if let Some(rung) = step_up.rung {
                fields.push(format!("step_up_rung={rung}"));
            }
        }
    }
    Ok(fields.join(" "))
}
