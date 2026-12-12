//! Provides `super-code packets wait` and `stop`: the lead's view of a started job
//! until it ends or stops, to support one place where the lead learns the outcome so
//! that a stopped request always reaches the person with its reason.

use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::stdout::print_to_stdout;
use super::start::{ATTEMPTS, UNFINISHED, attempts};
use super::{JobPlace, job_error, packets_of};
use crate::error::Error;
use crate::halt;
use crate::store::{JobField, PacketField, PacketRecord, Store};

const POLL: Duration = Duration::from_secs(2);
/// Packet statuses in which its orchestrator is still at work.
const WORKING: [&str; 2] = ["confirmed", "running"];

/// Marks a running packet whose orchestrator's run has ended: `unfinished`
/// when the run completed without `check done`, `failed` otherwise.
fn settle(store: &Store, packet: &PacketRecord) -> Result<(), Error> {
    let Some(run) = packet.run_id else {
        return Ok(());
    };
    if packet.status != "running" {
        return Ok(());
    }
    let status = store.run(Some(run))?.status;
    let settled = match status.as_str() {
        "running" => return Ok(()),
        "completed" => "unfinished",
        _ => "failed",
    };
    store.set_packet(&packet.job, &packet.id, PacketField::Status, &settled)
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
fn unfinished_text(
    place: &JobPlace,
    store: &Store,
    packets: &[PacketRecord],
) -> Result<String, Error> {
    let unfinished: Vec<&PacketRecord> = packets
        .iter()
        .filter(|packet| UNFINISHED.contains(&packet.status.as_str()))
        .collect();
    if unfinished.is_empty() {
        return Ok(String::new());
    }
    let mut spent = false;
    for packet in &unfinished {
        spent |= attempts(store, packet)? >= ATTEMPTS;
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
    Ok(format!(
        "Not finished: {}. The orchestrator ended before `super-code check done` accepted \
         its work. {next}\n",
        ids.join(", ")
    ))
}

/// True while a packet's orchestrator may still work, or any of its runs is
/// alive: an orchestrator that recorded `check done` may still start a worker,
/// and that work would miss the merge.
///
/// # Errors
/// The errors of the store.
pub(super) fn is_working(store: &Store, packet: &PacketRecord) -> Result<bool, Error> {
    if WORKING.contains(&packet.status.as_str()) {
        return Ok(true);
    }
    let runs = store.runs_of_packet(&packet.job, &packet.id)?;
    Ok(runs.iter().any(|run| run.status == "running"))
}

/// # Errors
/// The open halt, [`Error::Job`] at the timeout, and the errors of the store.
pub(super) fn wait(place: &JobPlace, store: &Store, timeout: Option<u64>) -> Result<(), Error> {
    let started = Instant::now();
    loop {
        halt::refuse_if_open(store)?;
        store.close_abandoned_runs()?;
        for packet in packets_of(place, store)? {
            settle(store, &packet)?;
        }
        let packets = packets_of(place, store)?;
        let job = store.job(&place.job)?;
        let stop = job
            .as_ref()
            .and_then(|job| job.stop_reason.as_deref())
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        let stopped = job.as_ref().is_some_and(|job| job.status == "stopped");
        let mut working = false;
        for packet in &packets {
            working |= is_working(store, packet)?;
        }
        if stopped || !working {
            let mut text: String = packets
                .iter()
                .map(|packet| packet_line(packet) + "\n")
                .collect();
            if let Some(stop) = &stop {
                text.push_str(&stop_text(place, &packets, stop));
            }
            if !stopped {
                text.push_str(&unfinished_text(place, store, &packets)?);
                if job.as_ref().is_some_and(|job| job.status == "running") {
                    store.set_job(&place.job, JobField::Status, &"ended")?;
                }
            }
            return print_to_stdout(&text);
        }
        if timeout.is_some_and(|seconds| started.elapsed() >= Duration::from_secs(seconds)) {
            let mut running = Vec::new();
            for packet in &packets {
                if is_working(store, packet)? {
                    running.push(packet.id.clone());
                }
            }
            return Err(job_error(
                &place.job,
                &format!("still at work after the timeout: {}", running.join(", ")),
            ));
        }
        thread::sleep(POLL);
    }
}

/// # Errors
/// The errors of the store and of stdout.
pub(super) fn stop(place: &JobPlace, store: &Store) -> Result<(), Error> {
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
        if WORKING.contains(&packet.status.as_str()) {
            store.set_packet(&packet.job, &packet.id, PacketField::Status, &"stopped")?;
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
