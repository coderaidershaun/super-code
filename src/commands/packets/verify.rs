//! Provides checks on the merged tree, to support final review so that the lead can distinguish
//! command results from agent judgements.

use std::path::Path;

use serde_json::Value;

use super::super::stdout::print_to_stdout;
use super::mend::{Failure, Mending};
use super::merge::started;
use super::validated::{self, Tally};
use super::{JobPlace, job_error, packets_of};
use crate::error::Error;
use crate::halt;
use crate::packets::runner::{Place, run_locked};
use crate::packets::validation::Level;
use crate::store::{CheckRecord, JobField, NewCheck, PacketRecord, RunRecord, Store};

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
        // A resumed run is the same agent again, not another worker.
        .filter(|run| {
            run.purpose != super::super::run::ORCHESTRATION
                && run.step.is_none()
                && run.resumed_from.is_none()
        })
        .map(|run| {
            let again = runs
                .iter()
                .filter(|other| other.resumed_from.is_some() && descends(runs, other, run.run))
                .count();
            let again = match again {
                0 => String::new(),
                count => format!(" (resumed {count} time(s))"),
            };
            format!(
                "run {} {} {}{again}",
                run.run,
                run.purpose,
                super::super::chosen::ran_text(run)
            )
        })
        .collect();
    let time = super::clean::minutes(crate::store::wall_ms(runs));
    let cost = super::clean::spend(runs);
    let decision = packet.decision.as_ref();
    let pattern = decision
        .and_then(super::super::orchestration::pattern_tag)
        .unwrap_or_else(|| "not recorded".to_owned());
    let workers = if workers.is_empty() {
        "none".to_owned()
    } else {
        workers.join(", ")
    };
    format!("Pattern {pattern}; workers: {workers}. {time}, {cost}.")
}

/// Whether `run` resumes, through the runs between, the run `first`.
fn descends(runs: &[RunRecord], run: &RunRecord, first: i64) -> bool {
    let mut current = run.resumed_from;
    while let Some(id) = current {
        if id == first {
            return true;
        }
        current = runs
            .iter()
            .find(|other| other.run == id)
            .and_then(|other| other.resumed_from)
            .filter(|previous| *previous < id);
    }
    false
}

/// What one pass of every check over the merged tree found.
struct Checked {
    /// The lines of the report: each packet, then each of its checks.
    text: String,
    failures: Vec<Failure>,
    /// Each packet whose orchestrator did not finish, as `o2 (unfinished)`.
    unfinished: Vec<String>,
    tallies: Vec<Tally>,
}

/// Runs every command check of every finished packet on the merged tree, and
/// reads each check that rests on an orchestrator's word.
///
/// # Errors
/// The halts `packet-missing` and `check-cannot-run`, and the errors of the store.
fn check_all(
    store: &Store,
    packets: &[PacketRecord],
    checked_in: &Path,
    base: &str,
    lock: &std::fs::File,
) -> Result<Checked, Error> {
    let mut env = vec![("SUPER_CODE_BASE".to_owned(), base.to_owned())];
    let mut text = String::new();
    let mut failures = Vec::new();
    let mut unfinished = Vec::new();
    let mut tallies = Vec::new();
    for packet in packets {
        let runs = store.runs_of_packet(&packet.job, &packet.id)?;
        text.push_str(&format!(
            "{} {}: {}. {}\n",
            packet.id,
            Value::from(packet.label.as_str()),
            packet.status,
            runs_line(packet, &runs)
        ));
        if !super::finished(&packet.status) {
            unfinished.push(format!("{} ({})", packet.id, packet.status));
            continue;
        }
        let validation = super::confirmed_validation(store, packet)?;
        let mut tally = Tally {
            id: packet.id.clone(),
            label: packet.label.clone(),
            by_command: 0,
            by_word: 0,
            musts: validation.must.len(),
            not_met: Vec::new(),
        };
        let records = store.checks(&packet.job, &packet.id)?;
        env.retain(|(name, _)| name != "SUPER_CODE_PACKET");
        env.push(("SUPER_CODE_PACKET".to_owned(), packet.dir.clone()));
        let place_of = Place {
            tree: checked_in,
            env: &env,
        };
        for (level, check) in validation.checks() {
            let own = own_result(&records, &check.id);
            let failure = |said: String| Failure {
                packet: packet.id.clone(),
                check: check.id.clone(),
                command: check.run.clone(),
                said,
            };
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
                    (Level::Must, _) => failures.push(failure(line.clone())),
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
            let outcome = run_locked(check, &place_of, lock).map_err(|error| {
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
                after_run: None,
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
                (false, Level::Must) => failures.push(failure(outcome.evidence())),
                (true, Level::Negotiable) => {}
                (false, Level::Negotiable) => tally
                    .not_met
                    .push((check.id.clone(), "fails on the merged tree".to_owned())),
            }
            text.push_str(&format!("   {} {line}\n", check.id));
        }
        tallies.push(tally);
    }
    Ok(Checked {
        text,
        failures,
        unfinished,
        tallies,
    })
}

/// # Errors
/// [`Error::Job`] before `merge`, [`Error::NotDone`] when a must still fails on
/// the merged tree after the agents that were given it, the halt
/// `check-cannot-run`, and the errors of the store.
pub(super) fn verify(place: &JobPlace, store: &Store, config: &str) -> Result<(), Error> {
    halt::refuse_if_open(store)?;
    let lock = place.lock_work(store)?;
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
    let Some(merged) = job.merged_tree.clone().filter(|_| job.status == "merged") else {
        return Err(job_error(
            &place.job,
            &format!(
                "it is not merged; run `super-code packets merge {}`",
                place.job
            ),
        ));
    };
    let base = job.base.clone().unwrap_or_default();
    super::super::run::require_idle(store, &place.job)?;
    super::artefacts::require(place, &top, Path::new(&merged), "merged")?;
    let checked_in = super::merge::project_in(Path::new(&merged), place, &top);
    let head = format!("Job {}, merged tree {merged}\n", place.job)
        + &super::screen::recorded_setup(place);
    let mending = Mending::of(place, store, config, (Path::new(&merged), &top, &base))?;
    let mut pending = validated::Candidate::pending(place, store, Path::new(&merged), &base)?;
    if pending.is_some() {
        for packet in &packets {
            super::confirmed_validation(store, packet)?;
            if !super::finished(&packet.status) {
                return Err(job_error(&place.job, "a packet changed during validation"));
            }
        }
    }
    // Each agent that was given a failure, in order.
    let mut mended: Vec<String> = Vec::new();
    let mut tried = mending.tried()?;
    if pending.is_none()
        && let Some(number) = mending.pending()?
    {
        for packet in &packets {
            super::confirmed_validation(store, packet)?;
        }
        mended.push(mending.mend(&[], number - 1)?);
        tried = number;
    }
    loop {
        let mut text = head.clone();
        let mut failures = Vec::new();
        let mut unfinished = Vec::new();
        let tree = Path::new(&merged);
        let attempt = if let Some(candidate) = pending.take() {
            text.push_str("Resuming the saved validation.\n");
            Some(candidate)
        } else {
            let original = validated::Original::capture(tree, store)?;
            let checked = check_all(store, &packets, &checked_in, &base, &lock)?;
            text.push_str(&checked.text);
            text.push_str(&super::delegation::report(store, &place.job, true)?);
            text.push_str(&super::super::chosen::report_blocks(
                store,
                job.policy_hash.as_deref(),
                &packets,
            )?);
            text.push_str(&mended.concat());
            failures = checked.failures;
            unfinished = checked.unfinished;
            if failures.is_empty() && unfinished.is_empty() {
                Some(validated::Candidate::plan(
                    place,
                    store,
                    tree,
                    &base,
                    checked.tallies,
                    config,
                    original,
                )?)
            } else {
                None
            }
        };
        if let Some(mut candidate) = attempt {
            let merged = tree;
            match candidate.commit(place, store, merged)? {
                Ok(()) => {
                    let line = candidate.record(place, store, merged, |expected| {
                        let actual = check_all(store, &packets, &checked_in, &base, &lock)?;
                        if !actual.failures.is_empty()
                            || !actual.unfinished.is_empty()
                            || actual.tallies != expected
                        {
                            return Err(Error::NotDone {
                                text: format!(
                                    "The commit candidate changed after the checks and no longer passes the same requirements. \
                                     The merged work is kept. Inspect the repository's hooks and rerun `super-code packets verify {}`.\n{}",
                                    place.job, actual.text
                                ),
                            });
                        }
                        Ok(())
                    })?;
                    store.set_job(&place.job, JobField::Status, &"verified")?;
                    mending.reset()?;
                    text.push_str(&line);
                    text.push('\n');
                    let files = validated::new_files(place, merged, &base);
                    text.push_str(&files.message_lines());
                    text.push('\n');
                    if let Some((run, reason)) = candidate.interruption {
                        print_to_stdout(&text)?;
                        return Err(Error::Paused {
                            job: place.job.clone(),
                            run,
                            reason: reason.as_str(),
                            command: "clean",
                        });
                    }
                    // The validated commit stands whatever the clean-up meets; the lead
                    // sees this report before the clean-up's halt, if one comes.
                    let cleaned = super::clean::clean(place, store, config, lock);
                    let cleaned = match cleaned {
                        Ok(cleaned) => cleaned,
                        Err(error) => {
                            print_to_stdout(&text)?;
                            return Err(error);
                        }
                    };
                    if cleaned.replayed.is_removed() || cleaned.prepared {
                        // The merged tree and the job's branch are gone: the report
                        // names neither, and each commit as the person's branch holds it.
                        let tree = format!(", merged tree {}", merged.display());
                        let branch = format!(" on super-code/{}/merged.", place.job);
                        let destination = match cleaned.prepared {
                            true => format!(" on super-code/{}/result.", place.job),
                            false => ", now on your branch.".to_owned(),
                        };
                        text = cleaned
                            .replayed
                            .named(&text.replacen(&tree, "", 1))
                            .replacen(&branch, &destination, 1);
                    }
                    // What was not done comes first: the person reads it before anything else.
                    return print_to_stdout(&(cleaned.undone + &text + &cleaned.report));
                }
                Err(hooks) => failures.push(Failure::of_hooks(hooks)),
            }
        }
        // A failure that a change to the files can end goes to one agent on the merged tree.
        if unfinished.is_empty() && mending.may_try(&failures, tried) {
            let line = match mending.mend(&failures, tried) {
                Ok(line) => line,
                Err(error) => {
                    print_to_stdout(&text)?;
                    return Err(error);
                }
            };
            mended.push(line);
            tried += 1;
            continue;
        }
        mending.reset()?;
        return not_done(place, &merged, &text, &unfinished, &failures, tried);
    }
}

/// The loud end: what failed, that nothing is committed, and where the work is.
fn not_done(
    place: &JobPlace,
    merged: &str,
    text: &str,
    unfinished: &[String],
    failures: &[Failure],
    tried: usize,
) -> Result<(), Error> {
    let mut head = String::new();
    if !unfinished.is_empty() {
        head.push_str(&format!(
            "An orchestrator did not finish its job: {}. ",
            unfinished.join(", ")
        ));
    }
    let musts: Vec<String> = (failures.iter())
        .filter(|failure| !failure.is_hooks())
        .map(Failure::name)
        .collect();
    if !musts.is_empty() {
        head.push_str(&format!(
            "A must fails on the merged tree: {}. ",
            musts.join(", ")
        ));
    }
    let hooks = failures.iter().find(|failure| failure.is_hooks());
    if hooks.is_some() {
        head.push_str("The repository's hooks refused the commit of the validated work. ");
    }
    if tried > 0 {
        head.push_str(&format!(
            "{tried} agent(s) were given it on the merged tree, and it still fails. "
        ));
    }
    let kept = format!(
        "The work is kept: the merged tree {merged} on the branch super-code/{}/merged, and \
         each orchestrator's worktree beside it.",
        place.job
    );
    print_to_stdout(&format!("{head}Nothing is committed. {kept}\n{text}"))?;
    let said = match hooks {
        Some(hooks) => format!(
            "the repository's hooks refused the commit of the validated work:\n{}\n",
            hooks.said
        ),
        None => String::new(),
    };
    Err(Error::NotDone {
        text: format!(
            "{said}job {}: {} orchestrator(s) unfinished, {} must(s) failing on the merged tree{}; \
             nothing is committed, so tell the person",
            place.job,
            unfinished.len(),
            musts.len(),
            match hooks {
                Some(_) => ", and the hooks refuse the commit",
                None => "",
            }
        ),
    })
}
