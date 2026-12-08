//! Provides the confirmation screen of a job and the hash that binds it to its
//! files, to support one confirmation by the person so that what they confirm is
//! exactly what the orchestrators get.

use std::fs;
use std::path::Path;

use super::super::stdout::print_to_stdout;
use super::{JobPlace, packets_of};
use crate::error::Error;
use crate::packets::validation::{Check, Level, Validation};
use crate::packets::{FITTED_FILE, JOB_FILE, VALIDATION_FILE, read_validation, sha256};
use crate::store::{PacketRecord, Store};

/// How many hex digits of the hash the screen shows and `confirm` needs.
pub(super) const SHORT_HASH: usize = 8;

/// The sha256 of every packet's files and decision, in packet order.
pub(super) fn job_hash(packets: &[PacketRecord]) -> String {
    let mut bytes = Vec::new();
    for packet in packets {
        let dir = Path::new(&packet.dir);
        bytes.extend(format!("{}\n{}\n", packet.id, packet.label).into_bytes());
        for file in [JOB_FILE, FITTED_FILE, VALIDATION_FILE] {
            bytes.extend(fs::read(dir.join(file)).unwrap_or_default());
            bytes.push(0);
        }
        let decision = packet.decision.as_ref().map(ToString::to_string);
        bytes.extend(decision.unwrap_or_default().into_bytes());
        bytes.push(0);
    }
    sha256(&bytes)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn check_lines(check: &Check, level: Level) -> Vec<String> {
    let mut lines = vec![format!("   {} {}", check.id, one_line(&check.check))];
    match (&check.run, &check.observe) {
        (Some(run), _) => lines.push(format!("      run: {}", one_line(run))),
        (None, Some(observe)) => lines.push(format!("      observe: {}", one_line(observe))),
        (None, None) => {}
    }
    if level == Level::Negotiable
        && let Some(waiver) = &check.waive_only_if
    {
        lines.push(format!("      waive only if: {}", one_line(waiver)));
    }
    lines
}

/// The lines of one packet on the screen.
fn packet_lines(packet: &PacketRecord, validation: &Validation, all: bool) -> Vec<String> {
    let mut lines = vec![format!(
        "{} {}",
        packet.id,
        serde_json::Value::from(packet.label.as_str())
    )];
    lines.push(format!("   {}", one_line(&validation.good)));
    if let Some(decision) = &packet.decision {
        lines.extend(super::super::orchestration::screen_lines(decision));
    }
    for check in &validation.must {
        lines.extend(check_lines(check, Level::Must));
    }
    match all {
        true => {
            for check in &validation.negotiable {
                lines.extend(check_lines(check, Level::Negotiable));
            }
        }
        false if !validation.negotiable.is_empty() => lines.push(format!(
            "   + {} negotiable (super-code packets show {} --all)",
            validation.negotiable.len(),
            packet.job
        )),
        false => {}
    }
    lines
}

/// The whole screen, with the confirm line when `hash` is given.
pub(super) fn screen(
    place: &JobPlace,
    packets: &[PacketRecord],
    all: bool,
    hash: Option<&str>,
) -> String {
    let mut lines = vec![format!(
        "Job {}: {} orchestrator(s).",
        place.job,
        packets.len()
    )];
    for packet in packets {
        match read_validation(&Path::new(&packet.dir).join(VALIDATION_FILE)) {
            Ok(validation) => lines.extend(packet_lines(packet, &validation, all)),
            Err(error) => lines.push(format!("{} validation.yaml: {error}", packet.id)),
        }
    }
    lines.push(
        "Each orchestrator works in its own copy of this folder. Commands above run with all permissions."
            .to_owned(),
    );
    lines.push("A must that cannot be met stops the whole request.".to_owned());
    if let Some(hash) = hash {
        lines.push(format!(
            "To confirm: super-code packets confirm {} --hash {}",
            place.job,
            &hash[..SHORT_HASH]
        ));
    }
    lines.join("\n") + "\n"
}

/// The latest result of each check of a packet, one line each.
fn record_lines(store: &Store, packet: &PacketRecord) -> Result<Vec<String>, Error> {
    let records = store.checks(&packet.job, &packet.id)?;
    let mut latest: Vec<&crate::store::CheckRecord> = Vec::new();
    for record in &records {
        match latest
            .iter_mut()
            .find(|kept| kept.check_id == record.check_id)
        {
            Some(kept) => *kept = record,
            None => latest.push(record),
        }
    }
    Ok(latest
        .iter()
        .map(|record| {
            let first = record.evidence.lines().next().unwrap_or_default();
            format!(
                "   {} {} ({}, {}): {}",
                record.check_id, record.result, record.source, record.phase, first
            )
        })
        .collect())
}

/// # Errors
/// The errors of the store and of stdout.
pub(super) fn show(place: &JobPlace, store: &Store, all: bool) -> Result<(), Error> {
    let packets = packets_of(place, store)?;
    let mut text = screen(place, &packets, all, None);
    for packet in &packets {
        let records = record_lines(store, packet)?;
        if records.is_empty() && packet.status == "written" {
            continue;
        }
        text.push_str(&format!("{} status={}\n", packet.id, packet.status));
        for line in records {
            text.push_str(&line);
            text.push('\n');
        }
    }
    print_to_stdout(&text)
}
