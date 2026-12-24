//! Provides packet preparation and confirmation, to support review so that changed files
//! require a new confirmation before launch.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use super::super::fit::{self, Calls};
use super::super::master::revisions;
use super::super::orchestration::checked_table;
use super::super::stdout::print_to_stdout;
use super::choice;
use super::screen::{SETUP_FILE, SHORT_HASH, Setup, job_hash, screen};
use super::{JobPlace, job_error, packets_of};
use crate::config::orchestration::Confirm;
use crate::config::{Configs, DEFAULT_NAME, prompt};
use crate::error::Error;
use crate::halt;
use crate::packets::{
    FITTED_FILE, JOB_FILE, MAX_JOB_WORDS, VALIDATION_FILE, file_hash, read_validation, sha256,
};
use crate::skills;
use crate::store::{Confirmation, PacketRecord, Store};

/// The first line of the fixed text every orchestrator gets after its job.
pub(in crate::commands) const FIXED_TEXT_HEAD: &str = "## How this job runs";

/// The faults of one packet's files.
fn faults_of(packet: &PacketRecord) -> Vec<String> {
    let dir = Path::new(&packet.dir);
    let mut faults = Vec::new();
    let job = fs::read_to_string(dir.join(JOB_FILE)).unwrap_or_default();
    let words = job.split_whitespace().count();
    if words == 0 {
        faults.push(format!("{}/{JOB_FILE}: it is empty", packet.id));
    } else if words > MAX_JOB_WORDS {
        faults.push(format!(
            "{}/{JOB_FILE}: it has {words} words; at most {MAX_JOB_WORDS}",
            packet.id
        ));
    }
    if job.contains(FIXED_TEXT_HEAD) {
        faults.push(format!(
            "{}/{JOB_FILE}: it holds the fixed text that super-code adds itself",
            packet.id
        ));
    }
    match read_validation(&dir.join(VALIDATION_FILE)) {
        Ok(validation) => faults.extend(
            validation
                .faults()
                .into_iter()
                .map(|fault| format!("{}/{VALIDATION_FILE}: {fault}", packet.id)),
        ),
        Err(error) => faults.push(format!("{}/{VALIDATION_FILE}: {error}", packet.id)),
    }
    faults
}

/// Refuses a job whose base is made: its orchestrators run, or have run, on
/// the files, decisions and confirmation it had then. A new fitting, decision
/// or confirmation would change them under the work, and put every packet
/// back to `confirmed` whatever its orchestrator had reached.
fn refuse_if_started(place: &JobPlace, store: &Store) -> Result<(), Error> {
    let job = store.job(&place.job)?;
    if job.as_ref().is_some_and(|job| job.status == "stopped") {
        return Err(job_error(
            &place.job,
            "the job was stopped. Its work is kept",
        ));
    }
    let started = job.is_some_and(|job| job.base.is_some());
    if !started {
        return Ok(());
    }
    Err(job_error(
        &place.job,
        &format!(
            "it has started, so its packets and its confirmation are closed; `super-code \
             packets show {}` prints the screen",
            place.job
        ),
    ))
}

/// Refuses a job whose orchestrators or agents would be started with a skill
/// that cannot be had. Found here it is a refusal with nothing to clear; found
/// by a run of the job it is a halt, with every orchestrator at work.
fn refuse_without_skills(place: &JobPlace, named: &[String]) -> Result<(), Error> {
    skills::check_names(named).map_err(|error| {
        let problem = format!(
            "nothing was started: {error}. Install or update `super-skills`, or change the \
             skills in the config, then run `super-code packets ready {}` again",
            place.job
        );
        job_error(&place.job, &problem)
    })
}

/// # Errors
/// [`Error::PacketsInvalid`] when a file breaks a rule, the halts of a faulty
/// table or policy and `prompt-fit-failed`, and the errors of the store, the
/// config and stdout.
pub(super) fn ready(place: &JobPlace, store: &Store, config: &str) -> Result<(), Error> {
    halt::refuse_if_open(store)?;
    refuse_if_started(place, store)?;
    let revised = revisions::before_review(store, &place.job, &place.dir, false)?;
    let asked = checked_table(&place.project, store)?.confirm == Confirm::Person;
    let packets = packets_of(place, store)?;
    super::new::require_complete(place, &packets)?;
    let faults: Vec<String> = packets.iter().flat_map(faults_of).collect();
    if !faults.is_empty() {
        print_to_stdout(&(faults.join("\n") + "\n"))?;
        return Err(Error::PacketsInvalid {
            count: faults.len(),
            job: place.job.clone(),
        });
    }

    let had_default = Configs::of(&place.project).path(DEFAULT_NAME).exists();
    prompt::write_default(&place.project)?;
    let setup = Setup::read(&place.project, config)?;
    refuse_without_skills(place, &setup.skills)?;
    for packet in &packets {
        let subject = format!("{} {}", packet.id, packet.label);
        let calls = Calls {
            cwd: &place.project,
            store,
            config,
            job: Some(&place.job),
            generation: None,
            step: super::super::decision::step::FIT_JOB,
            subject: &subject,
        };
        fit_packet(store, &calls, &setup, packet)?;
    }
    let packets = packets_of(place, store)?;
    let setup = setup.lines.join("\n") + "\n";
    let path = place.dir.join(SETUP_FILE);
    fs::write(&path, setup).map_err(|source| Error::Io { path, source })?;
    let hash = job_hash(place, &packets);
    let mut end = choice::config_lines(place, config, !had_default, asked);
    match asked {
        true => end.extend(choice::choice_lines(&place.job, &hash[..SHORT_HASH])),
        false => {
            // No one approves: what this screen shows is what may start.
            record_ready(
                store,
                &Confirmation {
                    job: &place.job,
                    hash: &hash,
                    said: NO_APPROVAL,
                    validations: validation_hashes(&packets)?,
                },
            )?;
            end.extend(choice::start_lines(&place.job, &hash[..SHORT_HASH]));
        }
    }
    print_to_stdout(&screen(place, &packets, false, end))?;
    if revised {
        revisions::reviewed(&place.dir)?;
    }
    Ok(())
}

/// What the job records as said when the table asks no one to approve.
const NO_APPROVAL: &str = "no approval asked (confirm: none)";

fn validation_hashes(packets: &[PacketRecord]) -> Result<BTreeMap<&str, String>, Error> {
    packets
        .iter()
        .map(|packet| {
            let path = Path::new(&packet.dir).join(VALIDATION_FILE);
            let contents = fs::read(&path).map_err(|source| Error::Io { path, source })?;
            Ok((packet.id.as_str(), sha256(&contents)))
        })
        .collect()
}

fn record_ready(store: &Store, review: &Confirmation<'_>) -> Result<(), Error> {
    if !store.confirm(review)? {
        return Err(job_error(
            review.job,
            "the job or its packets changed during confirmation. Inspect the job before retrying",
        ));
    }
    Ok(())
}

/// Fits a packet's job.md into fitted.md, unless it was fitted as it is now.
fn fit_packet(
    store: &Store,
    calls: &Calls<'_>,
    setup: &Setup,
    packet: &PacketRecord,
) -> Result<(), Error> {
    let dir = Path::new(&packet.dir);
    let job = fs::read_to_string(dir.join(JOB_FILE)).map_err(|source| Error::Io {
        path: dir.join(JOB_FILE),
        source,
    })?;
    let hash = sha256(job.as_bytes());
    let path = dir.join(FITTED_FILE);
    // The same job can need a different prompt for another model. Never
    // reuse an edited fitted.md or a decision made under other prompt rules.
    if packet.job_hash.as_deref() == Some(hash.as_str())
        && let Some(fit) = &packet.fit
        && fit["fit_context"] == setup.fit_context
        && path.is_file()
        && fit["fitted_hash"] == file_hash(&path)
    {
        return Ok(());
    }
    let mut fitted = match fit::try_improve(calls, &setup.receiver, job.trim_end()) {
        Ok(fitted) => fitted,
        Err(error @ Error::MasterLimit { .. }) => return Err(error),
        Err(error) => {
            if store.master_stopped(&packet.job)?
                || store
                    .job(&packet.job)?
                    .is_some_and(|job| job.status == "stopped")
            {
                return Err(job_error(
                    &packet.job,
                    "stopped during preparation. The job files are kept",
                ));
            }
            if let Error::NoDecision { run, .. } = &error
                && let Some(reason) = store.run(Some(*run))?.interruption
            {
                return Err(Error::Paused {
                    job: packet.job.clone(),
                    run: *run,
                    reason: reason.as_str(),
                    command: "packets ready",
                });
            }
            let message = format!("{}: {:#}", packet.id, anyhow::Error::new(error));
            return Err(halt::raise(store, "prompt-fit-failed", &message));
        }
    };
    let text = format!("{}\n", fitted.prompt.trim_end());
    fitted.record["fit_context"] = setup.fit_context.clone();
    fitted.record["fitted_hash"] = sha256(text.as_bytes()).into();
    fs::write(&path, text).map_err(|source| Error::Io { path, source })?;
    store.set_packet_fit(&packet.job, &packet.id, &hash, &fitted.record)
}

/// # Errors
/// [`Error::Job`] when the hash does not match the files now, and the errors of
/// the store and stdout.
pub(super) fn confirm(
    place: &JobPlace,
    store: &Store,
    hash: &str,
    said: &str,
) -> Result<(), Error> {
    let _lock = place.lock_work(store)?;
    refuse_if_started(place, store)?;
    revisions::before_review(store, &place.job, &place.dir, true)?;
    let packets = packets_of(place, store)?;
    super::new::require_complete(place, &packets)?;
    let now = job_hash(place, &packets);
    let given = hash.trim().to_lowercase();
    if given.len() < SHORT_HASH || !now.starts_with(&given) {
        return Err(job_error(
            &place.job,
            "the files or decisions changed since that screen, or the hash is wrong; run \
             `super-code packets ready` again and show the person the new screen",
        ));
    }
    if let Err(reason) = choice::check_said(said) {
        return Err(job_error(&place.job, &reason));
    }
    if packets.iter().any(|packet| packet.fit.is_none()) {
        return Err(job_error(
            &place.job,
            "a packet was never made ready; run `super-code packets ready` first",
        ));
    }
    record_ready(
        store,
        &Confirmation {
            job: &place.job,
            hash: &now,
            said: said.trim(),
            validations: validation_hashes(&packets)?,
        },
    )?;
    print_to_stdout(&format!(
        "confirmed job={} hash={} packets={}\n",
        place.job,
        &now[..SHORT_HASH],
        packets.len()
    ))
}
