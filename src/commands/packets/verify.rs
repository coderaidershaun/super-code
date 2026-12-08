//! Provides `super-code packets verify`, every command check run again on the merged
//! tree and the report the lead shows the person, to support one final word on the
//! whole request so that proof by command is never mixed up with an agent's word.

use std::path::Path;

use serde_json::Value;

use super::super::run::ORCHESTRATION;
use super::super::stdout::print_to_stdout;
use super::merge::{FINISHED, started};
use super::validated::{self, Tally};
use super::{JobPlace, job_error, packets_of};
use crate::error::Error;
use crate::halt;
use crate::packets::runner::{Place, run_check};
use crate::packets::validation::Level;
use crate::packets::{VALIDATION_FILE, read_validation};
use crate::store::{CheckRecord, JobField, NewCheck, PacketRecord, RunRecord, Store};
use crate::vendors::VendorName;

/// How many musts a packet's validation holds.
fn validation_musts(packet: &PacketRecord) -> usize {
    read_validation(&Path::new(&packet.dir).join(VALIDATION_FILE))
        .map_or(0, |validation| validation.must.len())
}

/// The latest record of `check` before the verify, from the packet's own work.
fn own_result<'a>(records: &'a [CheckRecord], check: &str) -> Option<&'a CheckRecord> {
    records
        .iter()
        .rev()
        .find(|record| record.check_id == check && record.phase != "verify")
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

/// The workers of a packet and its time and cost, in one line.
fn runs_line(packet: &PacketRecord, runs: &[RunRecord]) -> String {
    let workers: Vec<String> = runs
        .iter()
        .filter(|run| Some(run.run) != packet.run_id && run.purpose != "system-1")
        .map(|run| {
            format!(
                "run {} {} {}/{}/{}",
                run.run, run.purpose, run.vendor, run.model, run.effort
            )
        })
        .collect();
    let minutes = runs.iter().map(|run| run.elapsed_ms).max().unwrap_or(0) / 60_000;
    // A sum of no values is -0.0, which would print as $-0.00.
    let cost = runs
        .iter()
        .filter_map(|run| run.cost_usd)
        .fold(0.0, |sum, cost| sum + cost);
    let decision = packet.decision.as_ref();
    let pattern = decision
        .and_then(super::super::orchestration::pattern_tag)
        .unwrap_or_else(|| "-".to_owned());
    let workers = if workers.is_empty() {
        "none".to_owned()
    } else {
        workers.join(", ")
    };
    let skipped = skipped_additions(decision, runs);
    format!("Pattern {pattern}; workers: {workers}{skipped}. {minutes}m, ${cost:.2}.")
}

/// `; not run: critic (purpose critic)` for each addition the decision
/// recommended whose roles no run took: tracked, not enforced, since the
/// orchestrator may judge it needless.
fn skipped_additions(decision: Option<&Value>, runs: &[RunRecord]) -> String {
    let Some(choice) = decision.and_then(super::super::orchestration::choice_of) else {
        return String::new();
    };
    let ran = |purpose: &str| runs.iter().any(|run| run.purpose == purpose);
    let skipped: Vec<String> = choice
        .roles
        .iter()
        .filter(|role| role.of != choice.pattern)
        .filter(|role| !ran(&role.purpose) && !role.step_up.as_deref().is_some_and(ran))
        .map(|role| format!("{} (purpose {})", role.of, role.purpose))
        .collect();
    match skipped.is_empty() {
        true => String::new(),
        false => format!("; not run: {}", skipped.join(", ")),
    }
}

/// Each orchestrator run's use of its vendor's own sub-agent tool, and the
/// vendors whose tool names are not known.
fn outside_lines(store: &Store, packets: &[PacketRecord]) -> Result<String, Error> {
    let mut seen = Vec::new();
    let mut unknown: Vec<&'static str> = Vec::new();
    for packet in packets {
        for run in store.runs_of_packet(&packet.dir)? {
            if run.purpose != ORCHESTRATION {
                continue;
            }
            let Some(vendor) = VendorName::from_stored(&run.vendor) else {
                continue;
            };
            let names = vendor.vendor().facts().subagent_tools;
            if names.is_empty() {
                if !unknown.contains(&vendor.as_str()) {
                    unknown.push(vendor.as_str());
                }
                continue;
            }
            let mut used = 0;
            for (_, body) in store.events_after(run.run, 0)? {
                let event: Value = serde_json::from_str(&body).unwrap_or_default();
                let name = event["name"].as_str().unwrap_or_default();
                if event["type"] == "tool_call" && names.contains(&name) {
                    used += 1;
                }
            }
            if used > 0 {
                seen.push(format!(
                    "run {} ({} orchestrator) used its own sub-agent tool {used} times",
                    run.run, packet.id
                ));
            }
        }
    }
    let mut text = match seen.is_empty() {
        true => "Outside super-code: none seen.".to_owned(),
        false => format!("Outside super-code: {}.", seen.join("; ")),
    };
    if !unknown.is_empty() {
        text.push_str(&format!(" ({} runs: cannot tell.)", unknown.join(", ")));
    }
    Ok(text)
}

/// # Errors
/// [`Error::Job`] before `merge`, [`Error::NotDone`] when a must fails on the
/// merged tree, the halt `check-cannot-run`, and the errors of the store.
pub(super) fn verify(place: &JobPlace, store: &Store, config: &str) -> Result<(), Error> {
    halt::refuse_if_open(store)?;
    if store.validated_commit(&place.job)?.is_some() {
        // A second commit from the base would fold the clean-up's commits into it.
        return Err(job_error(
            &place.job,
            &format!(
                "it is verified and committed already; run `super-code clean {}` to resume its \
                 clean-up",
                place.job
            ),
        ));
    }
    let packets = packets_of(place, store)?;
    let (job, top) = started(place, store)?;
    let Some(merged) = job.merged_tree.clone() else {
        return Err(job_error(
            &place.job,
            &format!(
                "it is not merged; run `super-code packets merge {}`",
                place.job
            ),
        ));
    };
    let mut env = vec![(
        "SUPER_CODE_BASE".to_owned(),
        job.base.clone().unwrap_or_default(),
    )];
    let checked_in = super::merge::project_in(Path::new(&merged), place, &top);
    let mut text = format!("Job {}, merged tree {merged}\n", place.job);
    let mut failures = Vec::new();
    let mut tallies = Vec::new();
    for packet in &packets {
        let runs = store.runs_of_packet(&packet.dir)?;
        text.push_str(&format!(
            "{} {}: {}. {}\n",
            packet.id,
            Value::from(packet.label.as_str()),
            packet.status,
            runs_line(packet, &runs)
        ));
        if !FINISHED.contains(&packet.status.as_str()) {
            failures.push(format!(
                "{} ({}: its musts were not met)",
                packet.id, packet.status
            ));
            continue;
        }
        let mut tally = Tally {
            id: packet.id.clone(),
            label: packet.label.clone(),
            by_command: 0,
            by_word: 0,
            musts: validation_musts(packet),
            not_met: Vec::new(),
        };
        let validation =
            read_validation(&Path::new(&packet.dir).join(VALIDATION_FILE)).map_err(|error| {
                halt::raise(store, "packet-missing", &format!("{}: {error}", packet.dir))
            })?;
        let records = store.checks(&packet.job, &packet.id)?;
        env.retain(|(name, _)| name != "SUPER_CODE_PACKET");
        env.push(("SUPER_CODE_PACKET".to_owned(), packet.dir.clone()));
        let place_of = Place {
            tree: &checked_in,
            env: &env,
        };
        for (level, check) in validation.checks() {
            let own = own_result(&records, &check.id);
            if check.run.is_none() {
                let line = match own {
                    Some(record) if record.result == "pass" => {
                        format!(
                            "pass  orchestrator's word: {}",
                            first_line(&record.evidence)
                        )
                    }
                    Some(record) => format!("not met: {}", first_line(&record.evidence)),
                    None => "no record".to_owned(),
                };
                match (level, own.map(|record| record.result.as_str())) {
                    (Level::Must, Some("pass")) => tally.by_word += 1,
                    (Level::Must, _) => failures.push(format!("{} {}", packet.id, check.id)),
                    (Level::Negotiable, Some("pass")) => {}
                    (Level::Negotiable, _) => tally.not_met.push((
                        check.id.clone(),
                        own.map(|record| first_line(&record.evidence).to_owned())
                            .unwrap_or_else(|| "no record".to_owned()),
                    )),
                }
                text.push_str(&format!("   {} {line}\n", check.id));
                continue;
            }
            if level == Level::Negotiable && own.is_some_and(|record| record.result != "pass") {
                let reason = own
                    .map(|record| first_line(&record.evidence))
                    .unwrap_or_default();
                text.push_str(&format!("   {} not met: {reason}\n", check.id));
                tally.not_met.push((check.id.clone(), reason.to_owned()));
                continue;
            }
            let outcome = run_check(check, &place_of).map_err(|error| {
                let message = format!(
                    "{}: {} cannot run on the merged tree: {error}",
                    packet.id, check.id
                );
                halt::raise(store, "check-cannot-run", &message)
            })?;
            store.add_check(&NewCheck {
                job: &packet.job,
                packet: &packet.id,
                check_id: &check.id,
                result: if outcome.passed { "pass" } else { "fail" },
                evidence: &outcome.evidence(),
                source: "cli",
                phase: "verify",
                by_run: None,
                tree_hash: None,
            })?;
            let line = match (outcome.passed, own.map(|record| record.result.as_str())) {
                (true, _) => "pass  run by super-code on the merged tree".to_owned(),
                (false, Some("pass")) => format!(
                    "FAIL on the merged tree (passed in {}'s tree): {}",
                    packet.id,
                    outcome.fault.clone().unwrap_or_default()
                ),
                (false, _) => format!(
                    "FAIL on the merged tree: {}",
                    outcome.fault.clone().unwrap_or_default()
                ),
            };
            match (outcome.passed, level) {
                (true, Level::Must) => tally.by_command += 1,
                (false, Level::Must) => failures.push(format!("{} {}", packet.id, check.id)),
                (true, Level::Negotiable) => {}
                (false, Level::Negotiable) => tally
                    .not_met
                    .push((check.id.clone(), "fails on the merged tree".to_owned())),
            }
            text.push_str(&format!("   {} {line}\n", check.id));
        }
        tallies.push(tally);
    }
    text.push_str(&outside_lines(store, &packets)?);
    text.push('\n');
    if failures.is_empty() {
        let base = job.base.clone().unwrap_or_default();
        let committed = validated::commit(place, store, Path::new(&merged), &base, &tallies);
        let line = match committed {
            Ok(line) => line,
            Err(error) => {
                print_to_stdout(&text)?;
                return Err(error);
            }
        };
        store.set_job(&place.job, JobField::Status, &"verified")?;
        text.push_str(&line);
        text.push('\n');
        let files = validated::new_files(place, Path::new(&merged), &base);
        text.push_str(&files.message_lines());
        text.push('\n');
        // The validated commit stands whatever the clean-up meets; the lead
        // sees this report before the clean-up's halt, if one comes.
        let cleaned = super::clean::clean(place, store, config);
        let cleaned = match cleaned {
            Ok(cleaned) => cleaned,
            Err(error) => {
                print_to_stdout(&text)?;
                return Err(error);
            }
        };
        // What was not done comes first: the person reads it before anything else.
        return print_to_stdout(&(cleaned.undone + &text + &cleaned.report));
    }
    let head = format!(
        "A must fails on the merged tree: {}. Nothing is committed.\n",
        failures.join(", ")
    );
    print_to_stdout(&(head + &text))?;
    Err(Error::NotDone {
        text: format!(
            "job {}: {} must(s) fail on the merged tree",
            place.job,
            failures.len()
        ),
    })
}
