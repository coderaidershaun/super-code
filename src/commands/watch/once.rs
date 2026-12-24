//! Provides the plain lines of `super-code watch --once`, to support scripts
//! so that they can track live runs and jobs that need attention.

use std::collections::HashMap;

use super::super::fields::{field, identity_fields_with_status, list_or_dash, optional_field};
use super::super::halt::halt_line;
use super::super::run::CLEAN_ORCHESTRATION;
use super::activity::{Activity, View};
use super::data::CheckSummary;
use super::view::skills_of;
use crate::commands::master::Observation;
use crate::error::Error;
use crate::store::{CleanStep, JobRecord, PacketRecord, RunRecord, Store};

struct ActiveJob {
    recorded: String,
    observed: Observation,
}

/// Keep live run lines first, after any open halt. An assignment that needs
/// attention stays visible even when it no longer has a live agent.
///
/// # Errors
/// The errors of the store.
pub(super) fn lines(store: &Store) -> Result<String, Error> {
    store.close_abandoned_runs()?;
    let runs = store.runs_in_brief(0, true)?;
    let mut activity = Activity::read(store, &runs)?;
    // An open halt is the first thing a reader must see: no work goes on.
    let halts = store.halts(false)?;
    let mut lines: String = halts
        .iter()
        .map(|halt| format!("HALT {}\n", halt_line(halt)))
        .collect();
    let mut active = HashMap::new();
    let mut jobs = String::new();
    for job in store.jobs()? {
        let observed = activity.observe(store, &job, View::Once)?;
        let mut next = activity.next(store, &job, &observed)?;
        if next.is_some() && !halts.is_empty() {
            next = Some("super-code halt show".into());
        }
        if let Some(line) = job_line(&activity, &job, &observed, next.as_deref()) {
            jobs.push_str(&line);
            jobs.push('\n');
        }
        if activity.live(&job.id) {
            active.insert(
                job.id,
                ActiveJob {
                    recorded: job.status,
                    observed,
                },
            );
        }
    }
    let index: HashMap<_, _> = runs.iter().map(|run| (run.run, run)).collect();
    for run in runs.iter().rev().filter(|r| r.status == "running") {
        let observed = run.job.as_ref().and_then(|id| active.get(id));
        let turns = activity
            .recovery
            .turns(run.run)
            .iter()
            .filter_map(|id| index.get(id).copied());
        let (assigned, _) = skills_of(run, turns);
        lines.push_str(&run_line(store, run, &activity, observed, &assigned)?);
        lines.push('\n');
    }
    lines.push_str(&jobs);
    for (id, stopped) in activity.empty_masters.iter().rev() {
        let state = if *stopped {
            "stopped"
        } else if !halts.is_empty() {
            "halted"
        } else {
            "planning"
        };
        lines.push_str(&format!("master={id} status={state}\n"));
    }
    Ok(lines)
}

fn job_line(
    activity: &Activity,
    job: &JobRecord,
    observed: &Observation,
    next: Option<&str>,
) -> Option<String> {
    let state = observed.status.as_str();
    let pending = activity.members.contains_key(&job.id)
        && !matches!(state, "finished" | "removed" | "applied");
    let issues = observed
        .packets
        .iter()
        .filter(|p| {
            matches!(
                p.status.as_str(),
                "paused" | "blocked" | "failed" | "unfinished"
            )
        })
        .map(|p| format!("{}:{}", p.id, p.status))
        .collect::<Vec<_>>();
    if activity.live(&job.id) {
        if state != "stopping" && issues.is_empty() && observed.interruption.is_none() {
            return None;
        }
    } else if !pending
        && next.is_none()
        && !activity.unread.contains_key(&job.id)
        && !matches!(
            state,
            "busy"
                | "unavailable"
                | "stopping"
                | "stopped"
                | "paused"
                | "blocked"
                | "not_applied"
                | "partial"
                | "failed"
        )
    {
        return None;
    }
    let mut fields = vec![field("job", &job.id), field("status", state)];
    if let Some(stage) = observed.handoff.workflow {
        fields.push(field("workflow", stage.as_str()));
        if job.status != state {
            fields.push(field("recorded_status", &job.status));
        }
    }
    if let Some(review) = &observed.handoff.review {
        fields.push(field("review", review));
    }
    if let Some(run) = observed.handoff.review_run {
        fields.push(format!("review_run={run}"));
    }
    if let Some(error) = &observed.handoff.delivery_error {
        fields.push(field("delivery_error", error));
    }
    if observed.handoff.local_only {
        fields.push("local_only=true".into());
    }
    if let Some(next) = next {
        fields.push(field("next", next));
    }
    if state == "unavailable" {
        fields.push("folder=unreadable".into());
    }
    if let Some(reason) = job.stop_reason.as_ref().filter(|_| job.status == "stopped") {
        let stop: serde_json::Value = serde_json::from_str(reason).unwrap_or_default();
        let blocked = match (stop["packet"].as_str(), stop["check"].as_str()) {
            (Some(packet), Some(check)) => format!("{packet}/{check}"),
            _ => "-".to_owned(),
        };
        fields.push(field("blocked", &blocked));
        fields.push(format!(
            "reason={}",
            serde_json::Value::from(stop["reason"].as_str().unwrap_or("-"))
        ));
    }
    assignment_fields(&mut fields, activity, &job.id);
    if !issues.is_empty() {
        fields.push(field("packets", &issues.join(",")));
    }
    if let Some((run, reason)) = observed.interruption {
        fields.push(format!(
            "interrupted_run={run} interruption={}",
            reason.as_str()
        ));
        if let Some(pause) = observed.downtime() {
            fields.push(format!("agent={}", pause.agent));
            fields.push(optional_field("paused_at", pause.paused_at.as_ref()));
            if pause.estimated {
                fields.push("estimated=true".to_owned());
            }
        }
    }
    Some(fields.join(" "))
}

fn assignment_fields(fields: &mut Vec<String>, activity: &Activity, job: &str) {
    let member = activity.members.get(job);
    if let Some(member) = member {
        fields.push(format!("master={}", member.master));
        fields.push(field("assignment", &member.label));
    }
    if let Some(count) = activity.unread.get(job) {
        fields.push(format!("lead_unread={count}"));
    }
    if let Some(limit) = member.and_then(|member| activity.job_limits.get(&member.master)) {
        fields.push(format!("job_limit={limit}"));
    }
}

/// The clean-up's plan, and each concern's outcome as `prune:done`.
fn clean_up_fields(steps: &[CleanStep]) -> Vec<String> {
    let plan = steps.iter().find(|step| step.step == "plan");
    let outcomes: Vec<String> = Observation::outcomes(steps)
        .map(|(title, status)| format!("{title}:{status}"))
        .collect();
    vec![
        optional_field("plan", plan.map(|step| &step.detail)),
        format!("concerns={}", list_or_dash(&outcomes)),
    ]
}

/// The job, packet, pattern and its additions, checks passed and round of a run that works
/// for a packet; the last three only for the packet's orchestrator. A run
/// with a job and no packet, such as a decision or the clean-up, has its job.
fn packet_fields(
    store: &Store,
    run: &RunRecord,
    observed: Option<&Observation>,
    packet: Option<&PacketRecord>,
) -> Result<Vec<String>, Error> {
    let job_only = || run.job.iter().map(|job| field("job", job)).collect();
    if run.packet.is_none() {
        let mut fields: Vec<String> = job_only();
        if let (Some(observed), CLEAN_ORCHESTRATION) = (observed, run.purpose.as_str()) {
            fields.extend(clean_up_fields(&observed.steps));
        }
        return Ok(fields);
    };
    let Some(packet) = packet else {
        return Ok(job_only());
    };
    let mut fields = vec![
        format!("job={}", packet.job),
        format!("packet={}", packet.id),
        field("packet_status", &packet.status),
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
    let checks = CheckSummary::load(store, packet)?;
    if let Some(reason) = checks.unavailable {
        fields.push(field("validation", reason));
    }
    if let Some((passed, total)) = checks.musts {
        fields.push(format!("musts={passed}/{total}"));
    }
    if let Some((passed, total)) = checks.negotiables {
        fields.push(format!("negotiables={passed}/{total}"));
    }
    fields.push(format!("round={}", checks.round));
    Ok(fields)
}

/// What the agent is for first, then where it sits, then what it spent so far:
/// `tokens_from=turns` while the counts are a tally of its model calls.
fn run_line(
    store: &Store,
    run: &RunRecord,
    activity: &Activity,
    job: Option<&ActiveJob>,
    assigned: &[String],
) -> Result<String, Error> {
    let observed = job.map(|job| &job.observed);
    let elapsed_s = run.elapsed_ms / 1000;
    let packet = run
        .packet
        .as_ref()
        .and_then(|id| observed?.packets.iter().find(|packet| packet.id == *id));
    let status = activity.run_state(
        run,
        observed.map(|job| job.status.as_str()),
        packet.map(|p| p.status.as_str()),
    );
    let mut fields = vec![identity_fields_with_status(run, status)];
    fields.extend(packet_fields(store, run, observed, packet)?);
    if let Some(job) = job {
        fields.push(field("job_status", &job.observed.status));
        if let Some(stage) = job.observed.handoff.workflow {
            fields.push(field("workflow", stage.as_str()));
        }
        if job.recorded != job.observed.status {
            fields.push(field("job_recorded_status", &job.recorded));
        }
    }
    if let Some(step) = &run.step {
        fields.push(field("step", step));
    }
    if let Some(reason) = run.interruption {
        fields.push(field("interruption", reason.as_str()));
    }
    if status != run.status {
        fields.push(field("recorded_status", &run.status));
    }
    if let Some(job) = &run.job {
        assignment_fields(&mut fields, activity, job);
    }
    if activity.missing_recorders.contains(&run.run) {
        fields.push("recorder=missing".into());
    }
    fields.push(format!("elapsed_s={elapsed_s}"));
    fields.push(format!("agent={}", activity.recovery.agent(run.run)));
    if let Some(source) = run
        .skills_from
        .as_deref()
        .filter(|name| name.starts_with("concern:"))
    {
        fields.push(field("skills_from", source));
        if !run.skills.is_empty() {
            fields.push("skills_inline=true".into());
        }
    }
    if let Some(report) = activity.reports.get(&run.run) {
        fields.push(field("activity", &report.kind));
        fields.push(field("activity_at", &report.at));
        if let Some(tool) = &report.tool {
            fields.push(field("tool", tool));
        }
        if let Some(message) = report.messages.first() {
            fields.push(field("report", &message.text));
            fields.push(field("report_at", &message.at));
        }
    }
    fields.push(optional_field("session_id", run.session_id.as_ref()));
    if !run.native_session_ids.is_empty() {
        fields.push(field(
            "native_session_ids",
            &run.native_session_ids.join(","),
        ));
    }
    fields.extend([
        optional_field("parent", run.parent.as_ref()),
        field("skills", &list_or_dash(assigned)),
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
        if let Some(pause) = activity.recovery.pauses.get(&earlier) {
            fields.push(field("recovered_from", pause.reason.as_str()));
            fields.push(optional_field("downtime_ms", pause.downtime_ms.as_ref()));
        }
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
