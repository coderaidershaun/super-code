//! Provides peer-reviewed command corrections, to support validation recovery
//! so that the same checks run in the packet, on the merge and at delivery.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Approval, PacketPlace, Review, confirmed_validation, refused, review};
use crate::commands::{packets, profile, run, stdout::print_to_stdout};
use crate::error::Error;
use crate::halt;
use crate::packets::{project_of_packet, validation::Validation};
use crate::store::{CheckRecord, PacketRecord, RunRecord};

#[derive(clap::Args, Debug)]
pub(super) struct Proposal {
    /// The check whose command failed
    id: String,
    /// Replacement command testing the same requirement
    #[arg(long, value_name = "COMMAND")]
    run: String,
    /// Why the existing command is wrong
    #[arg(long)]
    reason: String,
    /// Cite a path:line and observation or a command in backticks and its output
    #[arg(long)]
    evidence: String,
}

#[derive(Deserialize, Serialize)]
struct Correction {
    id: String,
    original: String,
    run: String,
    validation_hash: String,
    failed_check: i64,
    by_run: i64,
    reason: String,
    evidence: String,
    review: Approval,
    at: String,
}

fn corrections(packet: &PacketRecord) -> Result<Vec<Correction>, Error> {
    let Some(value) = packet.decision.as_ref().and_then(|d| d.get("repairs")) else {
        return Ok(Vec::new());
    };
    serde_json::from_value(value.clone())
        .map_err(|error| refused(format!("invalid validation repair record: {error}")))
}

fn replace(validation: &mut Validation, id: &str, command: &str) -> Result<String, Error> {
    let run = validation
        .must
        .iter_mut()
        .chain(&mut validation.negotiable)
        .find(|check| check.id == id)
        .and_then(|check| check.run.as_mut())
        .ok_or_else(|| refused(format!("{id} is not a command check")))?;
    if run.trim() == command.trim() {
        return Err(refused(format!("{id} already runs this command")));
    }
    let original = std::mem::replace(run, command.to_owned());
    let faults = validation.faults();
    if !faults.is_empty() {
        return Err(refused(faults.join(". ")));
    }
    Ok(original)
}

/// Replay in order against the exact file the job confirmed. No other field of a check
/// can be amended, even when the reviewer approves.
pub(super) fn apply(packet: &PacketRecord, validation: &mut Validation) -> Result<(), Error> {
    for fix in corrections(packet)? {
        if packet.validation_hash.as_deref() != Some(&fix.validation_hash)
            || replace(validation, &fix.id, &fix.run)? != fix.original
        {
            return Err(refused(format!(
                "{} repair does not match the reviewed command",
                fix.id
            )));
        }
    }
    Ok(())
}

fn owner(place: &PacketPlace) -> Result<RunRecord, Error> {
    halt::refuse_if_open(&place.store)?;
    place.refuse_unless_working()?;
    place.refuse_unless_orchestrator()?;
    if place.job.said.as_deref() != Some(packets::NO_APPROVAL) {
        return Err(refused(
            "cannot amend checks explicitly confirmed by a person".into(),
        ));
    }
    run::writers_idle(&place.store, &place.packet, &[])?;
    if let Some(caller) = place.caller
        && place.packet.status == "running"
    {
        let owner = place.store.run(Some(caller))?;
        if owner.status == "running"
            && owner.purpose == run::ORCHESTRATION
            && owner.packet.as_deref() == Some(&place.packet.id)
            && owner.job.as_deref() == Some(&place.packet.job)
            && owner.interruption.is_none()
            && crate::process::alive(owner.recorder_pid)
        {
            return Ok(owner);
        }
    }
    Err(refused(
        "only the active orchestrator of a running packet can propose a repair".into(),
    ))
}

fn failure(place: &PacketPlace, id: &str, expected: Option<i64>) -> Result<CheckRecord, Error> {
    let latest = place
        .latest_all()?
        .into_iter()
        .rev()
        .find(|record| record.check_id == id);
    if expected.is_some() && latest.as_ref().map(|record| record.id) != expected {
        return Err(refused(format!(
            "{id} has a newer result. Request a fresh review"
        )));
    }
    let last = corrections(&place.packet)?
        .into_iter()
        .rev()
        .find(|fix| fix.id == id)
        .map(|fix| fix.failed_check);
    if let Some(record) = latest
        && record.source == "cli"
        && record.result == "fail"
        && record.by_run == place.caller
        && last.is_none_or(|previous| previous < record.id)
        && record.after_run == place.judged_run()?
        && record.tree_hash.is_some()
        && record.tree_hash == super::rounds::tree_hash(&place.tree)
    {
        return Ok(record);
    }
    Err(refused(format!(
        "{id} needs a failed command from this owner on the current work. Run `super-code check run {id}` first"
    )))
}

pub(super) fn propose(place: &PacketPlace, proposal: &Proposal) -> Result<(), Error> {
    let packet = &place.packet;
    let id = &proposal.id;
    let (proposer, failed) = {
        let _lock = packet.lock_current(&place.store)?;
        (owner(place)?, failure(place, id, None)?)
    };
    let original = replace(&mut place.validation.clone(), id, &proposal.run)?;
    let (level, check) = place
        .validation
        .find(id)
        .ok_or_else(|| refused(format!("there is no check {id}")))?;
    let project = project_of_packet(&place.dir).ok_or(Error::NoPacket)?;
    let config = profile::selected(
        &place.store,
        &project,
        Path::new(&place.job.dir),
        Some(&proposer.config),
    )?;
    let question = json!({
        "packet": packet.id, "goal": place.validation.good, "out_of_scope": place.validation.out_of_scope,
        "level": level.as_str(), "check": check, "failed_result": failed.evidence, "proposed_command": proposal.run
    });
    let approval = review(
        &place.store,
        &project,
        &Review {
            job: Some(&packet.job),
            config: &config,
            label: &format!("Review repair of {} {id}", packet.id),
            question: &question.to_string(),
            reason: &proposal.reason,
            evidence: &proposal.evidence,
        },
    )?;

    let correction = Correction {
        id: id.clone(),
        original,
        run: proposal.run.clone(),
        validation_hash: packet.validation_hash.clone().ok_or(Error::NoPacket)?,
        failed_check: failed.id,
        by_run: proposer.run,
        reason: proposal.reason.trim().to_owned(),
        evidence: proposal.evidence.trim().to_owned(),
        review: approval,
        at: crate::store::now_utc(),
    };
    record(place, correction)
}

// The reviewer is a separate run. Release the lock during review, then
// recheck the owner, command, result and checkout before saving anything.
fn record(place: &PacketPlace, correction: Correction) -> Result<(), Error> {
    let packet = &place.packet;
    let _lock = packet.lock_current(&place.store)?;
    confirmed_validation(packet)?;
    owner(place)?;
    let id = correction.id.clone();
    failure(place, &id, Some(correction.failed_check))?;
    let reviewer = correction.review.run;
    let mut repairs = corrections(packet)?;
    repairs.push(correction);
    let mut decision = packet.decision.clone().unwrap_or_else(|| json!({}));
    decision
        .as_object_mut()
        .ok_or_else(|| refused("invalid packet decision".into()))?
        .insert("repairs".into(), json!(repairs));
    place.store.save_decision(packet, &decision)?;
    print_to_stdout(&format!(
        "{id} correction approved by review run {reviewer}. Run `super-code check run {id}` to test it.\n"
    ))
}

pub(in crate::commands) fn repair_report(packet: &PacketRecord) -> Result<String, Error> {
    let mut report = String::new();
    for fix in corrections(packet)? {
        report.push_str(&format!(
            "   {} repair by run {} from {:?} to {:?}\n   Reason: {:?}\n   Evidence: {:?}\n   Approved by review run {}: {:?}\n",
            fix.id, fix.by_run, fix.original, fix.run, fix.reason, fix.evidence, fix.review.run, fix.review.reason
        ));
    }
    Ok(report)
}
