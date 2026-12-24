//! Provides command checks and packet outcomes, to support bounded retries so that the CLI
//! counts attempts and enforces blocking.

use super::super::stdout::print_to_stdout;
use super::{PacketPlace, refused, rounds};
use crate::error::Error;
use crate::halt;
use crate::packets::runner::{Outcome, Place, run_locked};
use crate::packets::validation::{Check, Level};

/// A launch failure gives no verdict on the work. Let the caller fix its
/// checkout and retry without stopping other jobs in the project.
pub(in crate::commands) fn run_command(
    packet: &str,
    check: &Check,
    place: &Place<'_>,
    lock: &std::fs::File,
) -> Result<Outcome, Error> {
    run_locked(check, place, lock).map_err(|source| Error::CheckLaunch {
        packet: packet.into(),
        check: check.id.clone(),
        tree: place.tree.to_owned(),
        source,
    })
}

/// The most lines of a failed command's output shown to the agent.
const SHOWN_LINES: usize = 30;

/// One command check as run now.
pub(super) struct Ran {
    pub(super) id: String,
    pub(super) outcome: Outcome,
    /// The id of its record in the store.
    pub(super) record: i64,
}

/// Runs the command checks named, or all of them, and records each result.
fn run_all(
    place: &PacketPlace,
    ids: &[String],
    phase: &str,
    lock: &std::fs::File,
) -> Result<Vec<Ran>, Error> {
    let chosen: Vec<(Level, &Check)> = match ids.is_empty() {
        true => place
            .validation
            .checks()
            .filter(|(_, check)| check.run.is_some())
            .collect(),
        false => {
            let mut chosen = Vec::new();
            for id in ids {
                let found = place.validation.find(id);
                let (level, check) =
                    found.ok_or_else(|| refused(format!("there is no check {id}")))?;
                if check.run.is_none() {
                    return Err(refused(format!(
                        "{id} has no command; record what you saw with `super-code check pass {id}`"
                    )));
                }
                chosen.push((level, check));
            }
            chosen
        }
    };
    let env = place.command_env();
    let where_ = Place {
        tree: &place.tree,
        env: &env,
    };
    let mut ran = Vec::new();
    for (_, check) in chosen {
        let outcome = run_command(&place.packet.id, check, &where_, lock)?;
        let result = if outcome.passed { "pass" } else { "fail" };
        let record = place.record(&check.id, result, &outcome.evidence(), "cli", phase)?;
        ran.push(Ran {
            id: check.id.clone(),
            outcome,
            record,
        });
    }
    Ok(ran)
}

/// What an agent reads about the checks just run.
pub(super) fn report(ran: &[Ran]) -> String {
    let mut text = String::new();
    for check in ran {
        match &check.outcome.fault {
            None => text.push_str(&format!("{} pass\n", check.id)),
            Some(fault) => {
                text.push_str(&format!("{} fail: {fault}\n", check.id));
                let lines: Vec<&str> = check.outcome.output.lines().collect();
                let start = lines.len().saturating_sub(SHOWN_LINES);
                for line in &lines[start..] {
                    text.push_str(&format!("  {line}\n"));
                }
            }
        }
    }
    text
}

/// # Errors
/// [`Error::CheckRefused`], [`Error::CheckLaunch`], and the errors of the
/// store and of stdout.
pub(super) fn run_checks(place: &PacketPlace, ids: &[String]) -> Result<(), Error> {
    halt::refuse_if_open(&place.store)?;
    place.refuse_unless_working()?;
    let lock = place.packet.lock_current(&place.store)?;
    let before = rounds::tree_hash(&place.tree);
    let ran = run_all(place, ids, "work", &lock)?;
    let said = rounds::count(place, &ran, before)?;
    print_to_stdout(&with_meter(place, report(&ran), &said)?)
}

/// The text of a check command, then what the counts call for, then the meter.
pub(super) fn with_meter(
    place: &PacketPlace,
    mut text: String,
    said: &[String],
) -> Result<String, Error> {
    for line in said {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&rounds::meter(place)?);
    text.push('\n');
    Ok(text)
}

/// Blocks a must: the packet's job ends here.
///
/// # Errors
/// The errors of the store and of stdout.
pub(super) fn block(place: &PacketPlace, id: &str, reason: &str, by: &str) -> Result<(), Error> {
    let said = rounds::block(place, id, reason, by)?;
    print_to_stdout(&with_meter(place, String::new(), &[said])?)
}

/// # Errors
/// [`Error::NotDone`] while a must is open or a negotiable has no result, and
/// the errors of running the checks.
pub(super) fn done(place: &PacketPlace) -> Result<(), Error> {
    halt::refuse_if_open(&place.store)?;
    place.refuse_unless_working()?;
    place.refuse_unless_orchestrator()?;
    let lock = place.packet.lock_current(&place.store)?;
    crate::commands::run::writers_idle(&place.store, &place.packet, &[])?;
    crate::commands::packets::artefacts::writers_done(&place.store, &place.packet)?;
    let before = rounds::tree_hash(&place.tree);
    let ran = run_all(place, &[], "done", &lock)?;
    let said = rounds::count(place, &ran, before)?;
    if said.iter().any(|line| line.contains("is blocked")) {
        return print_to_stdout(&with_meter(place, report(&ran), &said)?);
    }
    let latest = place.latest()?;
    let result_of = |id: &str| {
        latest
            .iter()
            .find(|record| record.check_id == id)
            .map(|record| (record.result.clone(), record.evidence.clone()))
    };
    let mut open_musts = Vec::new();
    let mut unrecorded = Vec::new();
    let mut not_met = Vec::new();
    for (level, check) in place.validation.checks() {
        match (level, result_of(&check.id)) {
            (Level::Must, Some((result, _))) if result == "pass" => {}
            (Level::Must, Some((_, evidence))) => {
                let first = evidence.lines().next().unwrap_or_default().to_owned();
                open_musts.push(format!("{} (fail: {first})", check.id));
            }
            (Level::Must, None) => open_musts.push(format!("{} (no record)", check.id)),
            (Level::Negotiable, None) => unrecorded.push(check.id.clone()),
            (Level::Negotiable, Some((result, _))) if result != "pass" => {
                not_met.push(check.id.clone());
            }
            (Level::Negotiable, Some(_)) => {}
        }
    }
    if !open_musts.is_empty() || !unrecorded.is_empty() {
        print_to_stdout(&with_meter(place, report(&ran), &said)?)?;
        let mut text = String::from("Not done.");
        if !open_musts.is_empty() {
            text.push_str(&format!(" Open musts: {}.", open_musts.join(", ")));
        }
        if !unrecorded.is_empty() {
            text.push_str(&format!(" {} has no record.", unrecorded.join(", ")));
        }
        text.push_str(
            " Fix them, or block a must that cannot be met. Then run super-code check done again.",
        );
        return Err(Error::NotDone { text });
    }
    let status = if not_met.is_empty() {
        "done"
    } else {
        "done_with_shortfalls"
    };
    place.set_status(status)?;
    let shortfalls = match not_met.is_empty() {
        true => String::new(),
        false => format!(" Negotiables not met: {}.", not_met.join(", ")),
    };
    let text = format!(
        "{}Done. All musts pass.{shortfalls}\nEnd your turn now with your report.\n",
        report(&ran)
    );
    print_to_stdout(&with_meter(place, text, &[])?)
}
