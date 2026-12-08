//! Provides `super-code packets ready` and `confirm`: the check of every packet, the
//! fitting of its prompt, and the record of what may start, to support starting only
//! what the screen showed so that a file changed since needs a new screen.

use std::fs;
use std::path::Path;

use super::super::config::configs_of;
use super::super::fit::{self, Calls};
use super::super::orchestration::checked_table;
use super::super::stdout::print_to_stdout;
use super::choice;
use super::clean::CLEAN_ORCHESTRATION;
use super::screen::{SETUP_FILE, SHORT_HASH, job_hash, screen, setup_lines};
use super::{JobPlace, job_error, packets_of};
use crate::config::orchestration::Confirm;
use crate::config::prompt::Receiver;
use crate::config::{Configs, DEFAULT_NAME, TIERS, tier_purpose};
use crate::error::Error;
use crate::halt;
use crate::packets::{
    FITTED_FILE, JOB_FILE, MAX_JOB_WORDS, VALIDATION_FILE, file_hash, read_validation, sha256,
};
use crate::skills;
use crate::store::{PacketRecord, Store};

/// The purpose of each orchestrator of a job.
pub(in crate::commands) const ORCHESTRATION: &str = "code-orchestration";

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
    let started = store.job(&place.job)?.is_some_and(|job| job.base.is_some());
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
fn refuse_without_skills(place: &JobPlace, config: &str) -> Result<(), Error> {
    let configs = configs_of(&place.project)?;
    let mut named = Vec::new();
    let tiers = TIERS.map(tier_purpose);
    for purpose in [ORCHESTRATION, CLEAN_ORCHESTRATION]
        .into_iter()
        .chain(tiers.iter().map(String::as_str))
    {
        named.extend(configs.resolve(config, purpose)?.agent.skills);
    }
    named.sort();
    named.dedup();
    skills::check_names(&named).map_err(|error| {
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
    let asked = checked_table(&place.project, store)?.confirm == Confirm::Person;
    let packets = packets_of(place, store)?;
    let faults: Vec<String> = packets.iter().flat_map(faults_of).collect();
    if !faults.is_empty() {
        print_to_stdout(&(faults.join("\n") + "\n"))?;
        return Err(Error::PacketsInvalid {
            count: faults.len(),
            job: place.job.clone(),
        });
    }

    refuse_without_skills(place, config)?;
    let had_default = Configs::of(&place.project).path(DEFAULT_NAME).exists();
    let agent = configs_of(&place.project)?
        .resolve(config, ORCHESTRATION)?
        .agent;
    let receiver = Receiver {
        vendor: agent.vendor,
        model: Some(agent.model),
        effort: Some(agent.effort),
        attended: false,
    };
    for packet in &packets {
        let subject = format!("{} {}", packet.id, packet.label);
        let calls = Calls {
            cwd: &place.project,
            store,
            config,
            job: Some(&place.job),
            step: super::super::decision::step::FIT_JOB,
            subject: &subject,
        };
        fit_packet(store, &calls, &receiver, packet)?;
    }
    let packets = packets_of(place, store)?;
    let setup = setup_lines(&place.project, config)?.join("\n") + "\n";
    let path = place.dir.join(SETUP_FILE);
    fs::write(&path, setup).map_err(|source| Error::Io { path, source })?;
    let hash = job_hash(place, &packets);
    let mut end = choice::config_lines(place, config, !had_default, asked);
    match asked {
        true => end.extend(choice::choice_lines(&place.job, &hash[..SHORT_HASH])),
        false => {
            // No one approves: what this screen shows is what may start.
            record_ready(place, store, &packets, &hash, NO_APPROVAL)?;
            end.extend(choice::start_lines(&place.job, &hash[..SHORT_HASH]));
        }
    }
    print_to_stdout(&screen(place, &packets, false, end))
}

/// What the job records as said when the table asks no one to approve.
const NO_APPROVAL: &str = "no approval asked (confirm: none)";

/// Records `hash` as what may start, and each validation file as it is now.
fn record_ready(
    place: &JobPlace,
    store: &Store,
    packets: &[PacketRecord],
    hash: &str,
    said: &str,
) -> Result<(), Error> {
    store.confirm_job(&place.job, hash, said)?;
    for packet in packets {
        let validation = file_hash(&Path::new(&packet.dir).join(VALIDATION_FILE));
        store.confirm_packet(&packet.job, &packet.id, &validation)?;
    }
    Ok(())
}

/// Fits a packet's job.md into fitted.md, unless it was fitted as it is now.
fn fit_packet(
    store: &Store,
    calls: &Calls<'_>,
    receiver: &Receiver,
    packet: &PacketRecord,
) -> Result<(), Error> {
    let dir = Path::new(&packet.dir);
    let job = fs::read_to_string(dir.join(JOB_FILE)).map_err(|source| Error::Io {
        path: dir.join(JOB_FILE),
        source,
    })?;
    let hash = sha256(job.as_bytes());
    if packet.job_hash.as_deref() == Some(hash.as_str()) && dir.join(FITTED_FILE).is_file() {
        return Ok(());
    }
    let fitted = fit::improve(calls, receiver, job.trim_end());
    if fitted.record["how"] == "failed" {
        let message = format!("{}: {}", packet.id, fitted.note);
        return Err(halt::raise(store, "prompt-fit-failed", &message));
    }
    let path = dir.join(FITTED_FILE);
    fs::write(&path, format!("{}\n", fitted.prompt.trim_end()))
        .map_err(|source| Error::Io { path, source })?;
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
    refuse_if_started(place, store)?;
    let packets = packets_of(place, store)?;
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
    record_ready(place, store, &packets, &now, said.trim())?;
    print_to_stdout(&format!(
        "confirmed job={} hash={} packets={}\n",
        place.job,
        &now[..SHORT_HASH],
        packets.len()
    ))
}
