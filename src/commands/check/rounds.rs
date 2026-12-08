//! Provides the counts of the orchestrator's loop — rounds, step-up, the block at
//! the cap and the stop of the request — and the meter, to support a loop that
//! super-code counts so that no agent's stamina decides when work stops.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use super::PacketPlace;
use super::run::Ran;
use crate::error::Error;
use crate::packets::scratch_path;
use crate::packets::validation::Level;
use crate::store::{CheckRecord, JobField, PacketField};

/// The loop's numbers, as the packet's decision recorded them.
struct Limits {
    step_up_after: i64,
    block_after: i64,
    max_rounds: i64,
}

fn limits(decision: Option<&Value>) -> Limits {
    let number = |key: &str, default: i64| {
        decision
            .and_then(|decision| decision["loop"][key].as_i64())
            .unwrap_or(default)
    };
    Limits {
        step_up_after: number("step_up_after", 2),
        block_after: number("block_after", 4),
        max_rounds: number("max_rounds", 8),
    }
}

/// True when a blocked must stops every orchestrator of the request.
fn stops_request(decision: Option<&Value>) -> bool {
    decision.and_then(|decision| decision["loop"]["on_block"].as_str()) != Some("packet")
}

/// The git tree of the work in `tree`, written through a temporary index so
/// that nothing of the person's is touched; `None` outside git.
pub(super) fn tree_hash(tree: &Path) -> Option<String> {
    let git = |args: &[&str], index: &Path| {
        Command::new("git")
            .args(args)
            .current_dir(tree)
            .env("GIT_INDEX_FILE", index)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
    };
    let index = scratch_path("index");
    let written = git(&["add", "-A"], &index).and_then(|_| git(&["write-tree"], &index));
    // A file left in the system's temporary folder harms nothing.
    let _ = fs::remove_file(&index);
    let hash = String::from_utf8_lossy(&written?.stdout).trim().to_owned();
    (!hash.is_empty()).then_some(hash)
}

/// The counted rounds in a row, newest first, in which `check` failed; a pass
/// at any time ends the row.
fn failed_in_a_row(records: &[CheckRecord], check: &str) -> i64 {
    let mut rounds = Vec::new();
    for record in records
        .iter()
        .rev()
        .filter(|record| record.check_id == check)
    {
        if record.result == "pass" {
            break;
        }
        if record.counted > 0 && record.result == "fail" && !rounds.contains(&record.counted) {
            rounds.push(record.counted);
        }
    }
    rounds.len() as i64
}

/// Counts the checks just run as a round when one failed on a changed tree,
/// and says what the counts now call for: a step-up, or a block.
///
/// # Errors
/// The errors of the store.
pub(super) fn count(place: &PacketPlace, ran: &[Ran]) -> Result<Vec<String>, Error> {
    if ran.iter().all(|check| check.outcome.passed) {
        return Ok(Vec::new());
    }
    let records = place.latest_all()?;
    let tree = tree_hash(&place.tree);
    let last = records.iter().rev().find(|record| record.counted > 0);
    if let (Some(last), Some(tree)) = (last, &tree)
        && last.tree_hash.as_deref() == Some(tree.as_str())
    {
        return Ok(vec![format!(
            "Not counted: the work has not changed since round {}.",
            last.counted
        )]);
    }
    let round = records
        .iter()
        .map(|record| record.counted)
        .max()
        .unwrap_or(0)
        + 1;
    for check in ran {
        place
            .store
            .mark_counted(check.record, round, tree.as_deref())?;
    }
    let records = place.latest_all()?;
    let limits = limits(place.packet.decision.as_ref());
    let mut said = Vec::new();
    let mut worst: Option<(&str, i64)> = None;
    for (level, check) in place.validation.checks() {
        let streak = failed_in_a_row(&records, &check.id);
        match level {
            Level::Must if streak >= limits.block_after => {
                let reason = format!("failed {streak} rounds in a row");
                said.push(block(place, &check.id, &reason, "super-code")?);
                return Ok(said);
            }
            Level::Must if streak >= limits.step_up_after && !place.packet.step_up_told => {
                said.push(step_up(place, &check.id, streak)?);
            }
            Level::Negotiable if streak == limits.block_after => {
                let reason = format!("not met: failed {streak} rounds in a row");
                place.record(&check.id, "fail", &reason, "cli", "work")?;
                said.push(format!("{} {reason}. Recorded; carry on.", check.id));
            }
            _ => {}
        }
        if level == Level::Must {
            let failed = records
                .iter()
                .filter(|record| record.check_id == check.id && record.counted > 0)
                .filter(|record| record.result == "fail")
                .count() as i64;
            if failed > worst.map_or(0, |(_, most)| most) {
                worst = Some((&check.id, failed));
            }
        }
    }
    let must_rounds = must_failed_rounds(place, &records);
    if must_rounds >= limits.max_rounds
        && let Some((id, _)) = worst
    {
        let reason = format!("{must_rounds} rounds with a failed must; {id} failed most");
        said.push(block(place, id, &reason, "super-code")?);
    }
    Ok(said)
}

fn must_failed_rounds(place: &PacketPlace, records: &[CheckRecord]) -> i64 {
    let mut rounds: Vec<i64> = records
        .iter()
        .filter(|record| record.counted > 0 && record.result == "fail")
        .filter(|record| {
            place
                .validation
                .find(&record.check_id)
                .is_some_and(|(level, _)| level == Level::Must)
        })
        .map(|record| record.counted)
        .collect();
    rounds.sort_unstable();
    rounds.dedup();
    rounds.len() as i64
}

fn step_up(place: &PacketPlace, id: &str, streak: i64) -> Result<String, Error> {
    place.store.set_packet(
        &place.packet.job,
        &place.packet.id,
        PacketField::StepUpTold,
        &true,
    )?;
    let higher = place.packet.decision.as_ref().and_then(|decision| {
        decision["choice"]["roles"][0]["step_up"]
            .as_str()
            .map(str::to_owned)
    });
    Ok(match higher {
        Some(purpose) => format!(
            "Step up: {id} failed {streak} rounds in a row. Start the next attempt with purpose {purpose}."
        ),
        None => format!(
            "Step up: {id} failed {streak} rounds in a row, and this role has no step-up purpose. Carry on."
        ),
    })
}

/// Blocks a must and stops what `loop.on_block` says: the whole request, or
/// only this packet. The runs of a stopped packet end within a second; those
/// of the blocked one after a grace that lets the orchestrator end.
///
/// # Errors
/// The errors of the store.
pub(super) fn block(
    place: &PacketPlace,
    id: &str,
    reason: &str,
    by: &str,
) -> Result<String, Error> {
    let source = if by == "super-code" { "cli" } else { "agent" };
    place.record(
        id,
        "blocked",
        &format!("blocked by {by}: {reason}"),
        source,
        "work",
    )?;
    place.set_status("blocked")?;
    let job = &place.packet.job;
    let check = place
        .validation
        .find(id)
        .map(|(_, check)| check.check.clone())
        .unwrap_or_default();
    let stop = json!({
        "packet": place.packet.id,
        "label": place.packet.label,
        "check": id,
        "text": check,
        "reason": reason,
        "by": by,
    });
    place
        .store
        .set_job(job, JobField::StopReason, &stop.to_string())?;
    if stops_request(place.packet.decision.as_ref()) {
        place.store.set_job(job, JobField::Status, &"stopped")?;
        for other in place.store.packets(job)? {
            if other.id != place.packet.id
                && ["confirmed", "running"].contains(&other.status.as_str())
            {
                place
                    .store
                    .set_packet(job, &other.id, PacketField::Status, &"stopped")?;
            }
        }
    }
    Ok(format!(
        "{id} is blocked. The request stops. Stop now, and end with the reason."
    ))
}

fn thousands(tokens: i64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..1_000_000 => format!("{}k", tokens / 1_000),
        _ => format!("{:.1}M", tokens as f64 / 1_000_000.0),
    }
}

/// One line of facts about the packet's runs so far: time, runs, tokens,
/// cost and round.
///
/// # Errors
/// The errors of the store.
pub(super) fn meter(place: &PacketPlace) -> Result<String, Error> {
    let runs = place.store.runs_of_packet(&place.packet.dir)?;
    let elapsed_ms = runs.iter().map(|run| run.elapsed_ms).max().unwrap_or(0);
    let running = runs.iter().filter(|run| run.status == "running").count();
    let ended = runs.iter().filter(|run| run.status != "running");
    let (mut input, mut output, mut cost) = (0, 0, 0.0);
    for run in ended {
        input += run.tokens_input.unwrap_or(0);
        output += run.tokens_output.unwrap_or(0);
        cost += run.cost_usd.unwrap_or(0.0);
    }
    let round = place
        .latest_all()?
        .iter()
        .map(|record| record.counted)
        .max()
        .unwrap_or(0);
    Ok(format!(
        "meter: {}m elapsed · {} runs ({running} running) · {} tokens in, {} out (ended runs) · ${cost:.2} · round {round}",
        elapsed_ms / 60_000,
        runs.len(),
        thousands(input),
        thousands(output),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_outside_git_has_no_tree_hash() {
        let folder = tempfile::tempdir().expect("tempdir");
        fs::write(folder.path().join("a.txt"), "a").expect("write");
        assert_eq!(tree_hash(folder.path()), None);
    }

    #[test]
    fn tokens_read_short() {
        assert_eq!(thousands(412_345), "412k");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(2_500_000), "2.5M");
    }
}
