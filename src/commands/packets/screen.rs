//! Provides the confirmation screen of a job and the hash that binds it to its
//! files, to support one confirmation by the person so that what they confirm is
//! exactly what the orchestrators get.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::super::config::configs_of;
use super::super::run::{CLEAN_ORCHESTRATION, ORCHESTRATION};
use super::super::stdout::print_to_stdout;
use super::super::{decision, fit};
use super::{JobPlace, packets_of};
use crate::config::orchestration::{self, OnBlock, Table};
use crate::config::prompt::{self, Receiver};
use crate::config::{Agent, CHALLENGER, TIERS, policy};
use crate::error::Error;
use crate::packets::validation::{Check, Level, Validation};
use crate::packets::{
    BRIEF_FILE, FITTED_FILE, JOB_FILE, VALIDATION_FILE, file_hash, read_validation, sha256,
};
use crate::store::{PacketRecord, Store};

/// How many hex digits of the hash the screen shows and `confirm` needs.
pub(super) const SHORT_HASH: usize = 8;

/// The setup a job is made ready with, kept in its folder: the models of its
/// orchestrators and of each tier, and the policy they work by.
pub(super) const SETUP_FILE: &str = "setup.txt";

/// The routes that need to work before any packet starts. Use the same
/// resolution for preflight, prompt reuse and the screen checked at launch.
pub(super) struct Setup {
    pub lines: Vec<String>,
    pub delivery: orchestration::Apply,
    pub skills: Vec<String>,
    pub receiver: Receiver,
    pub fit_context: Value,
}

impl Setup {
    /// # Errors
    /// The errors of the configs.
    pub fn read(project: &Path, config: &str) -> Result<Self, Error> {
        let configs = configs_of(project)?;
        let mut skills = Vec::new();
        let mut describe = |agent: &Agent| {
            let mut route = format!(
                "{}/{}/{}",
                agent.vendor.as_str(),
                agent.model,
                agent.effort.as_str()
            );
            if !agent.skills.is_empty() {
                skills.extend(agent.skills.iter().cloned());
                route.push_str(&format!(" [{}]", agent.skills.join(", ")));
            }
            route
        };

        let target = configs.resolve(config, ORCHESTRATION)?.agent;
        let build = describe(&target);
        let clean = describe(&configs.resolve(config, CLEAN_ORCHESTRATION)?.agent);
        let check = describe(&configs.resolve(config, decision::PURPOSE)?.agent);
        let rewrite = describe(&configs.resolve(config, fit::IMPROVE_PURPOSE)?.agent);
        let commit = configs.resolve(config, "git-commit")?;
        let commit = if commit.file == "built-in" || commit.agent.skills.is_empty() {
            "generated locally".to_owned()
        } else {
            describe(&commit.agent)
        };
        let mut tiers = Vec::new();
        for tier in TIERS.into_iter().chain([CHALLENGER]) {
            let route = describe(&configs.resolve_tier(config, tier)?.agent);
            tiers.push(format!("{tier} {route}"));
        }
        skills.sort();
        skills.dedup();
        let notes = file_hash(&prompt::path(project));
        let rules = file_hash(&orchestration::path(project));
        let delivery = Table::load(project)?.apply;
        let lines = vec![
            format!(
                "Orchestrators: {build}, and the clean-up {clean}, by .super-code/{} (sha {}).",
                policy::FILE,
                policy::short_hash(&policy::text(project))
            ),
            format!(
                "Config {config} (rules sha {}). Prompt check {check}, rewrite {rewrite} (notes sha {}).",
                &rules[..SHORT_HASH],
                &notes[..SHORT_HASH]
            ),
            format!("Commit subject: {commit}."),
            format!(
                "Delivery (apply: {}): {}",
                delivery.as_str(),
                delivery.description()
            ),
            format!("Tiers they start agents on: {}.", tiers.join(", ")),
        ];
        Ok(Self {
            lines,
            delivery,
            skills,
            receiver: Receiver {
                vendor: target.vendor,
                model: Some(target.model),
                effort: Some(target.effort),
                attended: false,
            },
            fit_context: json!({"config":config,"target":build,"check":check,"rewrite":rewrite,"notes":notes}),
        })
    }
}

/// # Errors
/// The errors of the configs.
pub(super) fn setup_lines(project: &Path, config: &str) -> Result<Vec<String>, Error> {
    Ok(Setup::read(project, config)?.lines)
}

/// The setup recorded for the job, as `packets ready` showed it.
pub(super) fn recorded_setup(place: &JobPlace) -> String {
    fs::read_to_string(place.dir.join(SETUP_FILE)).unwrap_or_default()
}

/// The sha256 of the job's setup, brief and every packet's files, in packet order.
pub(super) fn job_hash(place: &JobPlace, packets: &[PacketRecord]) -> String {
    let mut bytes = recorded_setup(place).into_bytes();
    bytes.push(0);
    bytes.extend(fs::read(place.dir.join(BRIEF_FILE)).unwrap_or_default());
    bytes.push(0);
    for packet in packets {
        let dir = Path::new(&packet.dir);
        bytes.extend(format!("{}\n{}\n", packet.id, packet.label).into_bytes());
        for file in [JOB_FILE, FITTED_FILE, VALIDATION_FILE] {
            bytes.extend(fs::read(dir.join(file)).unwrap_or_default());
            bytes.push(0);
        }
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

/// The whole screen, with `end` as its last lines.
pub(super) fn screen(
    place: &JobPlace,
    packets: &[PacketRecord],
    all: bool,
    end: Vec<String>,
) -> String {
    let mut lines = vec![format!(
        "Job {}: {} orchestrator(s).",
        place.job,
        packets.len()
    )];
    lines.extend(recorded_setup(place).lines().map(str::to_owned));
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
    let packet_only =
        Table::load(&place.project).is_ok_and(|table| table.rounds.on_block == OnBlock::Packet);
    let scope = if packet_only {
        "only its packet"
    } else {
        "the whole request"
    };
    lines.push(format!("A must that cannot be met stops {scope}."));
    lines.extend(end);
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
    let mut text = screen(place, &packets, all, Vec::new());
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
