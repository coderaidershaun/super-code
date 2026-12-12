//! Provides the counts of the orchestrator's loop — rounds, the rung of the policy's
//! ladder, the block at the cap and the stop of the request — and the meter, to support
//! a loop that super-code counts so that no agent's stamina decides when work stops.

use std::path::Path;

use serde_json::json;

use super::PacketPlace;
use super::run::Ran;
use crate::config::orchestration::{OnBlock, Rounds, Table};
use crate::error::Error;
use crate::packets::project_of_packet;
use crate::packets::validation::Level;
use crate::store::{CheckRecord, JobField, PacketField};

/// The loop's limits, from the project's table; the built-in one when the
/// project's cannot be read, so a broken table never lifts a limit.
fn limits(place: &PacketPlace) -> Rounds {
    let project = project_of_packet(&place.dir).unwrap_or_else(|| place.tree.clone());
    Table::load(&project)
        .or_else(|_| Table::built_in())
        .map(|table| table.rounds)
        .unwrap_or(Rounds {
            legacy_step_up_after: None,
            block_after: 5,
            max_rounds: 10,
            on_block: OnBlock::Request,
        })
}

/// The git tree of the work in `tree`, written through a temporary index so
/// that nothing of the person's is touched; `None` outside git.
pub(super) fn tree_hash(tree: &Path) -> Option<String> {
    crate::packets::git::work_tree(tree)
        .ok()
        .filter(|hash| !hash.is_empty())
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
/// and says what the counts now call for: the rung of the ladder, or a block. `before` is
/// the tree as the checks found it; a round records the tree as they left
/// it, so what a check writes never makes the next round look new.
///
/// # Errors
/// The errors of the store.
pub(super) fn count(
    place: &PacketPlace,
    ran: &[Ran],
    before: Option<String>,
) -> Result<Vec<String>, Error> {
    if ran.iter().all(|check| check.outcome.passed) {
        return Ok(Vec::new());
    }
    let records = place.latest_all()?;
    let tree = tree_hash(&place.tree);
    let last = records.iter().rev().find(|record| record.counted > 0);
    if let (Some(last), Some(before)) = (last, &before)
        && last.tree_hash.as_deref() == Some(before.as_str())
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
    let limits = limits(place);
    let (block_after, max_rounds) = (i64::from(limits.block_after), i64::from(limits.max_rounds));
    let mut said = Vec::new();
    let mut worst: Option<(&str, i64)> = None;
    // The highest rung above the first named this round: one step-up row.
    let mut top: Option<(&str, i64)> = None;
    for (level, check) in place.validation.checks() {
        let streak = failed_in_a_row(&records, &check.id);
        match level {
            Level::Must if streak >= block_after => {
                let reason = format!("failed {streak} rounds in a row");
                said.push(block(place, &check.id, &reason, "super-code")?);
                return Ok(said);
            }
            Level::Must if streak > 0 => {
                said.push(rung(&check.id, streak));
                if streak > 1 && streak > top.map_or(0, |(_, rung)| rung) {
                    top = Some((&check.id, streak));
                }
            }
            Level::Negotiable if streak == block_after => {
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
    // Rung 1 resumes the same agent; each rung above it is a step-up that the
    // packet's next new agent takes.
    if let Some((id, rung)) = top {
        place
            .store
            .add_step_up(&place.packet.job, &place.packet.id, round, id, rung)?;
    }
    let must_rounds = must_failed_rounds(place, &records);
    if must_rounds >= max_rounds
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

/// The rung of the policy's ladder that the `streak`-th failure in a row of
/// must `id` calls for; the ladder itself is described only in policy.md.
fn rung(id: &str, streak: i64) -> String {
    let rounds = if streak == 1 {
        "round"
    } else {
        "rounds in a row"
    };
    format!(
        "{id} failed {streak} {rounds}: take rung {streak} of the ladder, `## Choose` step 7 of the policy."
    )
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
    // A job-wide stop reason makes `packets wait` report that the request
    // stopped. Keep a packet-only block in that packet's check records.
    if limits(place).on_block == OnBlock::Packet {
        return Ok(format!(
            "{id} is blocked. Only this packet stops. Stop now, and end with the reason."
        ));
    }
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
    place.store.set_job(job, JobField::Status, &"stopped")?;
    for other in place.store.packets(job)? {
        if other.id != place.packet.id && ["confirmed", "running"].contains(&other.status.as_str())
        {
            place
                .store
                .set_packet(job, &other.id, PacketField::Status, &"stopped")?;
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
    let runs = place
        .store
        .runs_of_packet(&place.packet.job, &place.packet.id)?;
    let elapsed_ms = crate::store::wall_ms(&runs);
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
