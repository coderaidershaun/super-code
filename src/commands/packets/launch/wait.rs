//! Provides packet progress and stop commands, to support job recovery so that the lead sees
//! which agents stopped and why.

use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{ATTEMPTS, UNFINISHED, attempts};
use super::{JobPlace, job_error, packets_of};
use crate::commands::run::{PLAN, attempt, packet_work};
use crate::commands::stdout::print_to_stdout;
use crate::error::Error;
use crate::halt;
use crate::store::{PacketRecord, Recovery, Session, Store};

const POLL: Duration = Duration::from_secs(2);
// Covers the blocked owner's one minute to report, plus group shutdown.
const STOP_LIMIT: Duration = Duration::from_secs(90);
/// Packet statuses in which its orchestrator is still at work.
const WORKING: [&str; 2] = ["confirmed", "running"];

/// Watch and the master can preview the same outcome as a waiter without
/// claiming a packet that may still be under review.
pub(in crate::commands) fn settled_status(
    packet: &PacketRecord,
    sessions: &[Session],
) -> Option<&'static str> {
    if packet.status != "running" {
        return None;
    }
    let run = packet.run_id?;
    let members = attempt(sessions, &packet.id, run);
    let owner = members.iter().find(|s| s.run == run)?;
    if members.iter().any(|member| member.status == "running") {
        return None;
    }
    Some(
        if packet_work(sessions, &packet.id).interruption().is_some() {
            "paused"
        } else if owner.status == "completed" {
            "unfinished"
        } else {
            "failed"
        },
    )
}

fn settle(store: &Store, packet: &PacketRecord, sessions: &[Session]) -> Result<(), Error> {
    if settled_status(packet, sessions).is_some()
        && let Some(_lock) = packet.try_lock()?
        && let Some(settled) = settled_status(packet, &store.sessions(&packet.job)?)
    {
        store.transition_packet(packet, settled)?;
    }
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
            false if packets.iter().any(|packet| packet.status == "paused") => {
                "When the interruption is resolved, the start command above will retry this work in the same worktree.".to_owned()
            }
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
    let history = Recovery::from_sessions(sessions);
    let mut text = format!(
        "Inspect `super-code sessions {job}` for all {} runs and `super-code show <RUN>` for a report.\n",
        sessions.len()
    );
    for run in sessions {
        text.push_str(&format!(
            "  {} run={} parent={} {} {} session={} unread={} agent={}",
            run.packet.as_deref().unwrap_or("-"),
            run.run,
            json!(run.parent),
            run.vendor,
            run.status,
            json!(run.session_id),
            run.unread,
            history.agent(run.run)
        ));
        if let Some(previous) = run.resumed_from {
            text.push_str(&format!(" resumed_from={previous}"));
        }
        if let Some(reason) = run.interruption {
            text.push_str(&format!(" interruption={}", reason.as_str()));
        }
        text.push('\n');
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
            "Inspect `super-code downtime {job}`. Once the interruption is resolved, run \
             `super-code packets start {job}`, then `super-code packets wait {job}`. \
             Paused owners resume their sessions when available. Full contexts and expired or missing sessions start fresh. \
             Use `super-code packets start {job} --fresh` only if the saved sessions cannot continue. Completed packets stay closed.\n"
        ));
    }
    text
}

/// Keep the checkout reserved until every run exits. An owner can still
/// be writing its report after `check done` recorded acceptance.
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
    let mut stopping_since = None;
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
        let lock = place.try_lock()?;
        let job = store.job(&place.job)?;
        let stopped = job.as_ref().is_some_and(|job| job.status == "stopped");
        if !stopped && lock.is_none() {
            if delay().is_zero() {
                return Err(job_error(
                    &place.job,
                    "still at work after the timeout. Another command holds the job folder",
                ));
            }
            thread::sleep(delay());
            continue;
        }
        // A stop closes admission. Read the sessions afterwards to include
        // the last worker that registered just before the stop committed.
        store.close_abandoned_runs()?;
        let sessions = store.sessions(&place.job)?;
        if !stopped {
            for packet in store.packets(&place.job)? {
                settle(store, &packet, &sessions)?;
            }
        }
        let stop = job
            .as_ref()
            .and_then(|job| job.stop_reason.as_deref())
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        let packets = if stopped {
            store.packets(&place.job)?
        } else {
            packets_of(place, store)?
        };
        if !stopped && packets.iter().any(|p| p.status == "confirmed") {
            crate::commands::master::allow_job(store, &place.job)?;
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
        // A supervising lead may itself be the caller of packets wait.
        // A permanent stop still waits for that lead to exit.
        let caller = if stopped { None } else { halt::calling_run() };
        let live = active_runs(&sessions, caller);
        if lock.is_some() && live.is_empty() && (stopped || running.is_empty()) {
            let mut text: String = packets
                .iter()
                .map(|packet| packet_line(packet) + "\n")
                .collect();
            text.push_str(&handoff(&place.job, &sessions));
            if let Some(stop) = &stop {
                text.push_str(&stop_text(place, &packets, stop));
            }
            if !stopped {
                if store.master_stopped(&place.job)? {
                    text.push_str(&format!(
                        "The master has paused this job. Keep the worktrees and inspect `super-code resume {}` before continuing.\n",
                        place.job
                    ));
                } else {
                    text.push_str(&paused_text(&place.job, &packets));
                    text.push_str(&unfinished_text(place, &sessions, &packets));
                }
                if job.as_ref().is_some_and(|job| job.status == "running")
                    && !store.transition_job(&place.job, "running", "ended")?
                {
                    // A simultaneous stop won. Report its reason and wait
                    // for any remaining workers on the next pass.
                    continue;
                }
            }
            return print_to_stdout(&text);
        }
        if stopped
            && timeout.is_none()
            && stopping_since.get_or_insert_with(Instant::now).elapsed() >= STOP_LIMIT
        {
            return Err(still_stopping(&place.job, &live));
        }
        if delay().is_zero() {
            if stopped {
                return Err(still_stopping(&place.job, &live));
            }
            if let Some(job) = &job
                && !live.is_empty()
                && crate::commands::master::LiveJob::from_sessions(&sessions)
                    .is_some_and(|agents| agents.wrapping_up(&job.status, &packets))
            {
                return Err(job_error(
                    &place.job,
                    &format!("wrapping up after the timeout. Waiting for {live} to exit"),
                ));
            }
            let what = if running.is_empty() {
                live
            } else {
                running.join(", ")
            };
            return Err(job_error(
                &place.job,
                &format!("still at work after the timeout: {what}"),
            ));
        }
        drop(lock);
        thread::sleep(delay());
    }
}

fn active_runs(sessions: &[Session], caller: Option<i64>) -> String {
    sessions
        .iter()
        .filter(|s| s.status == "running")
        .filter(|s| Some(s.run) != caller || s.step.as_deref() != Some(PLAN))
        .map(|s| format!("run {}", s.run))
        .collect::<Vec<_>>()
        .join(", ")
}

fn still_stopping(job: &str, live: &str) -> Error {
    let live = if live.is_empty() {
        "while another command holds the job folder"
    } else {
        live
    };
    job_error(
        job,
        &format!(
            "still stopping {live}. Worktrees are reserved. Inspect `super-code sessions {job}` and retry `super-code packets wait {job}`"
        ),
    )
}

/// A launcher or prompt check may hold the job folder while its agents
/// run. The store serializes this request with new registrations.
fn request_stop(store: &Store, job: &str) -> Result<(), Error> {
    let reason = json!({"by": "the person", "reason": "the person asked to stop"});
    store.stop_job(job, &reason)
}

/// # Errors
/// A timeout names every run still holding the job open.
pub(in crate::commands::packets) fn stop(
    place: &JobPlace,
    store: &Store,
    timeout: u64,
) -> Result<(), Error> {
    request_stop(store, &place.job)?;
    let started = Instant::now();
    loop {
        store.close_abandoned_runs()?;
        let live = active_runs(&store.sessions(&place.job)?, None);
        // A launcher may still own the folder before its first registration.
        if live.is_empty() && place.try_lock()?.is_some() {
            break;
        }
        let left = Duration::from_secs(timeout).saturating_sub(started.elapsed());
        if left.is_zero() {
            return Err(still_stopping(&place.job, &live));
        }
        thread::sleep(left.min(Duration::from_millis(100)));
    }
    let stopped: Vec<_> = store
        .packets(&place.job)?
        .into_iter()
        .filter(|p| p.status == "stopped")
        .map(|p| p.id)
        .collect();
    print_to_stdout(&format!(
        "stopped job={} packets={}\n",
        place.job,
        match stopped.is_empty() {
            true => "-".to_owned(),
            false => stopped.join(","),
        }
    ))
}
