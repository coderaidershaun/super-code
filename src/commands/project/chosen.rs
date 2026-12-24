//! Provides recorded model, skill and policy choices, to support watch and final reports so
//! that they show the decisions made during the job.

use serde_json::Value;

use crate::store::{PacketRecord, RunRecord, StepUp, Store};

/// `tier small`, or `purpose code-lead` for a run started by purpose.
pub(in crate::commands) fn tier_of(run: &RunRecord) -> String {
    match run.purpose.strip_prefix("tier-") {
        Some(tier) => format!("tier {tier}"),
        None => format!("purpose {}", run.purpose),
    }
}

/// The model a vendor reported running, when it is not the one asked for: a
/// reported name that holds the asked one, as `claude-opus-5-5` holds `opus`,
/// is the same model.
pub(in crate::commands) fn other_model(run: &RunRecord) -> Option<&str> {
    let reported = run.model_reported.as_deref()?;
    let same = reported.to_lowercase().contains(&run.model.to_lowercase());
    (!same).then_some(reported)
}

/// `claude/haiku/low`; with a model other than the one asked for, both, loudly.
pub(in crate::commands) fn ran_text(run: &RunRecord) -> String {
    match other_model(run) {
        None => format!("{}/{}/{}", run.vendor, run.model, run.effort),
        Some(reported) => format!(
            "{}/{reported}/{} (NOT THE MODEL ASKED FOR: {})",
            run.vendor, run.effort, run.model
        ),
    }
}

/// Where the vendor, model and effort came from: the config, and each that a
/// flag replaced with the config's own value beside it.
pub(in crate::commands) fn chosen_from(run: &RunRecord) -> String {
    let mut text = format!("from config {}", run.config);
    let replaced = run.overridden.as_ref().and_then(Value::as_object);
    for (field, was) in replaced.into_iter().flatten() {
        text.push_str(&format!(
            "; {field} given with --{field} (config: {})",
            was.as_str().unwrap_or("-")
        ));
    }
    text
}

/// `audit-smells-kit, from a concern`, or `none, from the config`.
pub(in crate::commands) fn skills_text(run: &RunRecord) -> String {
    let skills = match run.skills.is_empty() {
        true => "none".to_owned(),
        false => run.skills.join(", "),
    };
    let from = match run.skills_from.as_deref() {
        Some("concern") => "listed by a concern",
        Some(source) if source.starts_with("concern:") => {
            let names = source.trim_start_matches("concern:");
            return if run.skills.is_empty() {
                format!("none assigned for {names}")
            } else {
                format!("{skills}, supplied inline for {names}")
            };
        }
        Some("caller") => "named by the caller",
        Some(_) => "from the config",
        None => "not recorded",
    };
    format!("{skills}, {from}")
}

/// `fan-out+critic by step 4: <the step's text>`.
pub(in crate::commands) fn pattern_text(decision: &Value) -> Option<String> {
    let tag = super::orchestration::pattern_tag(decision)?;
    let pattern = &decision["pattern"];
    Some(
        match (pattern["step"].as_i64(), pattern["step_text"].as_str()) {
            (Some(step), Some(text)) => format!("{tag} by step {step}: {text}"),
            _ => format!("{tag}, by no step"),
        },
    )
}

/// `round 2 (M1) rung 2, taken by run 5`, each step-up so, or `none`.
pub(in crate::commands) fn step_ups_text(step_ups: &[StepUp]) -> String {
    let told: Vec<String> = step_ups
        .iter()
        .map(|step_up| {
            let mut at = match (step_up.round, &step_up.check_id) {
                (Some(round), Some(check)) => format!("round {round} ({check})"),
                _ => "told".to_owned(),
            };
            if let Some(rung) = step_up.rung {
                at.push_str(&format!(" rung {rung}"));
            }
            match step_up.taken_by {
                Some(run) => format!("{at}, taken by run {run}"),
                None => format!("{at}, not taken"),
            }
        })
        .collect();
    match told.is_empty() {
        true => "none".to_owned(),
        false => told.join("; "),
    }
}

/// The first 8 digits of a hash, or `-`.
pub(in crate::commands) fn short(hash: Option<&str>) -> String {
    hash.map_or_else(|| "-".to_owned(), |hash| hash.chars().take(8).collect())
}

/// One agent's choices in a line: `run 5 tier small claude/haiku/low from
/// config default; skills a, from the config; role critic; resumes run 4`.
fn agent_line(run: &RunRecord) -> String {
    let mut line = format!(
        "run {} {} {} {}; skills {}",
        run.run,
        tier_of(run),
        ran_text(run),
        chosen_from(run),
        skills_text(run)
    );
    if let Some(role) = &run.role {
        line.push_str(&format!("; role {role}"));
    }
    if let Some(earlier) = run.resumed_from {
        line.push_str(&format!("; resumes run {earlier}"));
    }
    line
}

/// What one run departed from: a model other than the one asked for, a flag
/// over the config, an inexact run, skills the caller named.
fn departures_of(run: &RunRecord) -> Vec<String> {
    let mut found = Vec::new();
    if let Some(reported) = other_model(run) {
        found.push(format!(
            "run {} asked for {} and ran {reported}",
            run.run, run.model
        ));
    }
    if run.overridden.is_some() {
        found.push(format!("run {}: {}", run.run, chosen_from(run)));
    }
    if let Some(reason) = &run.inexact {
        found.push(format!("run {} ran inexactly: {reason}", run.run));
    }
    if run.skills_from.as_deref() == Some("caller") {
        found.push(format!(
            "run {} was given skills its config and no concern lists: {}",
            run.run,
            run.skills.join(", ")
        ));
    }
    found
}

/// The final report's `Decisions` block, facts only, and its `Departures`
/// block: each packet's pattern, step-ups and agents, then what any of them
/// did other than the config, the table or a step-up asked.
///
/// # Errors
/// The errors of the store.
pub(in crate::commands) fn report_blocks(
    store: &Store,
    policy_hash: Option<&str>,
    packets: &[PacketRecord],
) -> Result<String, crate::error::Error> {
    let mut decisions = format!("Decisions, by policy {}:\n", short(policy_hash));
    let mut departures = Vec::new();
    for packet in packets {
        let runs = store.runs_of_packet(&packet.job, &packet.id)?;
        let step_ups = store.step_ups(&packet.job, &packet.id)?;
        let pattern = packet.decision.as_ref().and_then(pattern_text);
        decisions.push_str(&format!(
            "  {}: pattern {}; step-ups {}\n",
            packet.id,
            pattern.unwrap_or_else(|| "not recorded".to_owned()),
            step_ups_text(&step_ups)
        ));
        for run in runs.iter().filter(|run| run.step.is_none()) {
            decisions.push_str(&format!("    {}\n", agent_line(run)));
            departures.extend(departures_of(run));
        }
        for step_up in step_ups.iter().filter(|step_up| step_up.taken_by.is_none()) {
            departures.push(format!(
                "{}: a step-up told at {} was taken by no agent",
                packet.id,
                step_up_text_at(step_up)
            ));
        }
    }
    let departures = match departures.is_empty() {
        true => "Departures: none.\n".to_owned(),
        false => format!("Departures:\n  {}\n", departures.join("\n  ")),
    };
    Ok(decisions + &departures)
}

fn step_up_text_at(step_up: &StepUp) -> String {
    step_up
        .round
        .map_or_else(|| "a round".to_owned(), |round| format!("round {round}"))
}
