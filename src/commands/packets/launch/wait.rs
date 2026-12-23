//! Provides packet progress and stop commands, to support job recovery so that the lead sees
//! which agents stopped and why.

use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{ATTEMPTS, UNFINISHED, attempts};
use super::{JobPlace, job_error, packets_of};
use crate::commands::run::{attempt, interrupted};
use crate::commands::stdout::print_to_stdout;
use crate::error::Error;
use crate::halt;
use crate::store::{JobField, PacketRecord, Session, Store};

const POLL: Duration = Duration::from_secs(2);
/// Packet statuses in which its orchestrator is still at work.
const WORKING: [&str; 2] = ["confirmed", "running"];

/// Marks a running packet whose orchestrator's run has ended: `unfinished`
/// when the run completed without `check done`, `failed` otherwise.
fn settle(store: &Store, packet: &PacketRecord, sessions: &[Session]) -> Result<(), Error> {
    let Some(run) = packet.run_id else {
        return Ok(());
    };
    if packet.status != "running"
        || !sessions
            .iter()
            .any(|s| s.run == run && s.status != "running")
    {
        return Ok(());
    }
    let Some(_lock) = packet.try_lock()? else {
        return Ok(());
    };
    let sessions = store.sessions(&packet.job)?;
    let members = attempt(&sessions, &packet.id, run);
    if members.iter().any(|member| member.status == "running") {
        return Ok(());
    }
    let settled = if interrupted(&members).is_some() {
        "paused"
    } else if members
        .iter()
        .any(|member| member.run == run && member.status == "completed")
    {
        "unfinished"
    } else {
        "failed"
    };
    store.transition_packet(packet, settled)?;
    Ok(())
}

fn packet_line(packet: &PacketRecord) -> String {
    let run = packet
        .run_id
        .map_or_else(|| "-".to_owned(), |run| run.to_string());
    format!(
        "{} status={} run={run} label={}",
        packet.id,
        packet.status,
        Value::from(packet.label.as_str())
    )
}

/// What the lead reads when a block stopped the request.
fn stop_text(place: &JobPlace, packets: &[PacketRecord], stop: &Value) -> String {
    let by = match stop["by"].as_str() {
        Some("super-code") => format!("by super-code: {}", stop["reason"].as_str().unwrap_or("")),
        Some(other) => format!("by {other}"),
        None => "by super-code".to_owned(),
    };
    let stopped: Vec<String> = packets
        .iter()
        .filter(|packet| packet.status == "stopped")
        .map(|packet| format!("{} {}", packet.id, Value::from(packet.label.as_str())))
        .collect();
    let trees: Vec<&str> = packets
        .iter()
        .filter_map(|packet| packet.tree.as_deref())
        .collect();
    let mut trees = trees;
    trees.dedup();
    let head = match stop["check"].as_str() {
        Some(check) => format!(
            "Request {} stopped: {} {} cannot meet {check} {}",
            place.job,
            stop["packet"].as_str().unwrap_or("?"),
            stop["label"],
            stop["text"].as_str().unwrap_or("")
        ),
        None => format!(
            "Request {} stopped by {}.",
            place.job,
            stop["by"].as_str().unwrap_or("?")
        ),
    };
    format!(
        "{head}\nReason: {}   ({by})\nStopped: {}. Worktrees are kept: {}.\nTell the person.\n",
        stop["reason"].as_str().unwrap_or("none given"),
        match stopped.is_empty() {
            true => "none".to_owned(),
            false => stopped.join(", "),
        },
        trees.join(", ")
    )
}

/// What the lead does about the packets whose orchestrator ended before
/// `check done` accepted its work: start each once more, or tell the person.
fn unfinished_text(place: &JobPlace, sessions: &[Session], packets: &[PacketRecord]) -> String {
    let unfinished: Vec<&PacketRecord> = packets
        .iter()
        .filter(|packet| packet.status != "paused" && UNFINISHED.contains(&packet.status.as_str()))
        .collect();
    if unfinished.is_empty() {
        return String::new();
    }
    let mut spent = Vec::new();
    let mut eligible = Vec::new();
    for &packet in &unfinished {
        if attempts(sessions, packet) >= ATTEMPTS {
            spent.push(packet);
        } else {
            eligible.push(packet);
        }
    }
    let mut text = String::new();
    for (unfinished, spent) in [(eligible, false), (spent, true)] {
        if unfinished.is_empty() {
            continue;
        }
        let ids: Vec<&str> = unfinished.iter().map(|packet| packet.id.as_str()).collect();
        let trees: Vec<&str> = unfinished
            .iter()
            .filter_map(|packet| packet.tree.as_deref())
            .collect();
        let job = &place.job;
        let next = match spent {
            false => format!(
                "Run `super-code packets start {job}` to start each once more in its worktree, \
             where its work so far is kept, then `super-code packets wait {job}` again."
            ),
            true => format!(
                "That has happened {ATTEMPTS} times, so it is not started again, and nothing of \
             this job is committed without it. Tell the person. The work so far is kept: {}.",
                trees.join(", ")
            ),
        };
        text.push_str(&format!(
            "Not finished: {}. The orchestrator ended before `super-code check done` accepted \
         its work. {next}\n",
            ids.join(", ")
        ));
    }
    text
}

fn handoff(job: &str, sessions: &[Session]) -> String {
    let mut text = format!(
        "Inspect `super-code sessions {job}` for all {} runs and `super-code show <RUN>` for a report.\n",
        sessions.len()
    );
    for run in sessions {
        text.push_str(&format!(
            "  {} run={} parent={} {} {} session={} unread={}\n",
            run.packet.as_deref().unwrap_or("-"),
            run.run,
            json!(run.parent),
            run.vendor,
            run.interruption
                .map_or(run.status.as_str(), |kind| kind.as_str()),
            json!(run.session_id),
            run.unread
        ));
        if !run.native_session_ids.is_empty() {
            text.push_str(&format!(
                "    native sessions reported by run {}: {}\n",
                run.run,
                json!(run.native_session_ids)
            ));
        }
    }
    text
}

fn paused_text(job: &str, packets: &[PacketRecord]) -> String {
    let mut text = String::new();
    let mut paused = false;
    for packet in packets.iter().filter(|p| p.status == "paused") {
        paused = true;
        text.push_str(&format!(
            "Paused {}. Work kept in {}.\n",
            packet.id,
            packet.tree.as_deref().unwrap_or("-")
        ));
    }
    if paused {
        text.push_str(&format!(
            "Once capacity is available, run \
             `super-code packets start {job}`, then `super-code packets wait {job}`. A full context starts fresh. Completed packets stay closed.\n"
        ));
    }
    text
}

/// True while a packet's orchestrator may still work, or any of its runs is
/// alive: an orchestrator that recorded `check done` may still start a worker,
/// and that work would miss the merge.
pub(in crate::commands::packets) fn is_working(
    sessions: &[Session],
    packet: &PacketRecord,
) -> bool {
    WORKING.contains(&packet.status.as_str())
        || sessions
            .iter()
            .any(|run| run.status == "running" && run.packet.as_deref() == Some(&packet.id))
}

/// # Errors
/// The open halt, [`Error::Job`] at the timeout, and the errors of the store.
pub(in crate::commands::packets) fn wait(
    place: &JobPlace,
    store: &Store,
    timeout: Option<u64>,
) -> Result<(), Error> {
    let started = Instant::now();
    let delay = || {
        timeout.map_or(POLL, |seconds| {
            Duration::from_secs(seconds)
                .saturating_sub(started.elapsed())
                .min(POLL)
        })
    };
    loop {
        halt::refuse_if_open(store)?;
        // Do not mark a previous generation ended while a new start is
        // claiming packets. Release the lock before each polling delay.
        let Some(lock) = place.try_lock()? else {
            if delay().is_zero() {
                return Err(job_error(
                    &place.job,
                    "still at work after the timeout. Another command holds the job folder",
                ));
            }
            thread::sleep(delay());
            continue;
        };
        store.close_abandoned_runs()?;
        let sessions = store.sessions(&place.job)?;
        for packet in packets_of(place, store)? {
            settle(store, &packet, &sessions)?;
        }
        let packets = packets_of(place, store)?;
        let job = store.job(&place.job)?;
        let stop = job
            .as_ref()
            .and_then(|job| job.stop_reason.as_deref())
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        let stopped = job.as_ref().is_some_and(|job| job.status == "stopped");
        if !stopped && packets.iter().any(|p| p.status == "confirmed") {
            return Err(job_error(
                &place.job,
                &format!(
                    "some orchestrators have not started. Run `super-code packets start {}` to launch only missing work",
                    place.job
                ),
            ));
        }
        let running: Vec<_> = packets
            .iter()
            .filter(|packet| is_working(&sessions, packet))
            .map(|packet| packet.id.as_str())
            .collect();
        if stopped || running.is_empty() {
            let mut text: String = packets
                .iter()
                .map(|packet| packet_line(packet) + "\n")
                .collect();
            text.push_str(&handoff(&place.job, &sessions));
            if let Some(stop) = &stop {
                text.push_str(&stop_text(place, &packets, stop));
            }
            if !stopped {
                text.push_str(&paused_text(&place.job, &packets));
                text.push_str(&unfinished_text(place, &sessions, &packets));
                if job.as_ref().is_some_and(|job| job.status == "running") {
                    store.transition_job(&place.job, "running", "ended")?;
                }
            }
            return print_to_stdout(&text);
        }
        if delay().is_zero() {
            return Err(job_error(
                &place.job,
                &format!("still at work after the timeout: {}", running.join(", ")),
            ));
        }
        drop(lock);
        thread::sleep(delay());
    }
}

/// # Errors
/// The errors of the store and of stdout.
pub(in crate::commands::packets) fn stop(place: &JobPlace, store: &Store) -> Result<(), Error> {
    let _lock = place.lock()?;
    let packets = packets_of(place, store)?;
    if store.validated_commit(&place.job)?.is_some() {
        return Err(job_error(
            &place.job,
            "the job has already passed validation. No orchestrators remain to stop",
        ));
    }
    let reason = json!({"by": "the person", "reason": "the person asked to stop"});
    store.set_job(&place.job, JobField::StopReason, &reason.to_string())?;
    store.set_job(&place.job, JobField::Status, &"stopped")?;
    let mut stopped = Vec::new();
    for packet in &packets {
        if WORKING.contains(&packet.status.as_str())
            && store.transition_packet(packet, "stopped")?
        {
            stopped.push(packet.id.clone());
        }
    }
    print_to_stdout(&format!(
        "stopped job={} packets={}\n",
        place.job,
        match stopped.is_empty() {
            true => "-".to_owned(),
            false => stopped.join(","),
        }
    ))
}
