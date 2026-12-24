//! Provides packet validation commands, to support orchestrator review so that a packet can
//! finish only when every must passes.

mod pattern;
mod repair;
mod review;
mod rounds;
mod run;
mod validation;

pub(in crate::commands) use repair::repair_report;
pub(in crate::commands) use review::{Approval, Review, review};
pub(in crate::commands) use run::run_command;
pub(in crate::commands) use validation::{confirmed_validation, preserve_validation};

use std::fs;
use std::path::{Path, PathBuf};

use super::fields::field;
use super::stdout::print_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::halt;
use crate::packets::project_of_packet;
use crate::packets::validation::{Level, Validation, has_anchor, paths_in};
use crate::store::{CheckRecord, JobRecord, NewCheck, PacketRecord, Store};
use pattern::{pattern_name, record_pattern};

/// Run and record the checks of a packet's validation; the job is done only when every must passes.
#[derive(clap::Args)]
#[command(after_help = "\
The packet is the folder in SUPER_CODE_PACKET, which `super-code packets start` sets for each
orchestrator, or --packet DIR.

Checks with a command are run by super-code (`check run`); no agent can record them. A check
without a command is recorded by the orchestrator with its evidence (`check pass`). A
negotiable that cannot be met is recorded with its reason (`check fail`), and the work goes
on. A must that cannot be met is blocked (`check block`), which stops the job. `check done`
runs every command again and accepts the job only when every must passes and every
negotiable has a result. `check pattern` records the pattern the orchestrator chose by
policy.md, for `watch` and the final report.

If validation.yaml is missing or changed, use `check restore`. To correct a faulty
command, use `check repair ID --run COMMAND --reason WHY --evidence PROOF` after a
recorded failure. A fresh reviewer must approve. Rerun the check to obtain a result.")]
pub struct CheckOptions {
    #[command(subcommand)]
    action: Action,

    /// The packet folder [default: SUPER_CODE_PACKET]
    #[arg(long, global = true, value_name = "DIR", env = "SUPER_CODE_PACKET")]
    packet: Option<PathBuf>,

    #[command(flatten)]
    store: StoreOptions,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Print each check with its latest result
    List,
    /// Restore the exact reviewed validation.yaml and save any changed copy alongside it
    Restore,
    /// Ask an independent agent to review a correction to a failed command
    Repair(repair::Proposal),
    /// Run the checks that have a command: those named, or all of them
    Run {
        /// The checks to run [default: every check with a command]
        ids: Vec<String>,
    },
    /// Record a check without a command as passed, with where it was seen
    Pass {
        id: String,
        /// Where it was seen and what: a path with its line, or a command and its output
        #[arg(long)]
        evidence: String,
    },
    /// Record a negotiable as not met, with why it cannot be met
    Fail {
        id: String,
        #[arg(long)]
        reason: String,
    },
    /// Block a must that cannot be met; this stops the job
    Block {
        id: String,
        #[arg(long)]
        reason: String,
    },
    /// Run every command check again, and accept the job when every must passes
    Done,
    /// Record the pattern chosen by the policy, with its additions and why
    Pattern {
        /// Such as freehand or fan-out, as policy.md names it
        #[arg(value_parser = pattern_name)]
        pattern: String,
        /// An addition, such as critic; repeat for several
        #[arg(long = "add", value_name = "ADDITION", value_parser = pattern_name)]
        adds: Vec<String>,
        /// The number of the step of `## Choose` in policy.md that settled the pattern
        #[arg(long, value_name = "N")]
        step: u32,
        /// Why, in one line of at most 160 characters
        #[arg(long)]
        reason: String,
    },
}

/// The packet a check command works on, read and checked.
pub(super) struct PacketPlace {
    pub(super) store: Store,
    pub(super) job: JobRecord,
    pub(super) packet: PacketRecord,
    pub(super) dir: PathBuf,
    pub(super) validation: Validation,
    /// Where the work is, and where commands run.
    pub(super) tree: PathBuf,
    /// The run of the agent that called, from SUPER_CODE_RUN.
    pub(super) caller: Option<i64>,
}

/// Packet statuses in which work, and so checking, goes on.
const WORKING: [&str; 2] = ["confirmed", "running"];

impl PacketPlace {
    fn open(store: Store, packet: PacketRecord) -> Result<PacketPlace, Error> {
        let dir = PathBuf::from(&packet.dir);
        let validation = confirmed_validation(&packet)?;
        let Some(job) = store.job(&packet.job)? else {
            return Err(Error::PacketUnknown { dir });
        };
        let tree = match &packet.tree {
            Some(tree) => PathBuf::from(tree),
            None => project_of_packet(&dir).unwrap_or_else(|| PathBuf::from(".")),
        };
        Ok(PacketPlace {
            store,
            job,
            packet,
            dir,
            validation,
            tree,
            caller: halt::calling_run(),
        })
    }

    /// A queued packet has no checkout yet. It may be inspected or blocked,
    /// but a check must never fall back to the person's project directory.
    fn check_slot(&self, action: &Action) -> Result<Option<fs::File>, Error> {
        if matches!(action, Action::List | Action::Block { .. })
            || self.store.master_for_job(&self.packet.job)?.is_none()
        {
            return Ok(None);
        }
        if self.packet.tree.is_none() || self.packet.run_id.is_none() || self.job.base.is_none() {
            return Err(refused(format!(
                "wait for `super-code packets start {}` before checking this assignment",
                self.packet.job
            )));
        }
        self.store.close_abandoned_runs()?;
        if self
            .store
            .sessions(&self.packet.job)?
            .iter()
            .any(|run| run.status == "running" && Some(run.run) == self.caller)
        {
            return Ok(None);
        }
        let project = project_of_packet(&self.dir).ok_or(Error::NoPacket)?;
        let job = super::packets::JobPlace::of(&project, &self.packet.job)?;
        job.lock_work(&self.store).map(Some)
    }

    /// Refuses a change to a packet whose work is over.
    fn refuse_unless_working(&self) -> Result<(), Error> {
        super::master::allow_job(&self.store, &self.packet.job)?;
        if self.packet.status == "running" {
            let sessions = self.store.sessions(&self.packet.job)?;
            super::run::packet_work(&sessions, &self.packet.id).require_resolved()?;
        }
        if WORKING.contains(&self.packet.status.as_str()) {
            return Ok(());
        }
        Err(Error::CheckRefused {
            reason: format!(
                "packet {} is {}; it records nothing more",
                self.packet.id, self.packet.status
            ),
        })
    }

    /// Only the orchestrator judges: the run `packets start` started, or a
    /// run resumed from it. Before start, only a caller outside any run.
    fn refuse_unless_orchestrator(&self) -> Result<(), Error> {
        let allowed = match (self.packet.run_id, self.caller) {
            (None, None) => true,
            (Some(orchestrator), Some(caller)) => self.descends_from(caller, orchestrator)?,
            _ => false,
        };
        if allowed {
            return Ok(());
        }
        Err(Error::CheckRefused {
            reason: "only the orchestrator of this packet records a judgement; a worker can \
                     run `check list` and `check run`"
                .to_owned(),
        })
    }

    fn descends_from(&self, run: i64, orchestrator: i64) -> Result<bool, Error> {
        let mut current = Some(run);
        while let Some(id) = current {
            if id == orchestrator {
                return Ok(true);
            }
            current = self
                .store
                .run(Some(id))?
                .resumed_from
                .filter(|previous| *previous < id);
        }
        Ok(false)
    }

    pub(super) fn record(
        &self,
        check_id: &str,
        result: &str,
        evidence: &str,
        source: &str,
        phase: &str,
    ) -> Result<i64, Error> {
        self.store
            .add_check(&self.new_check(check_id, result, evidence, source, phase)?)
    }

    /// A block needs the same judgement as any other result, but must
    /// commit it in the transaction that stops the packet.
    fn new_check<'a>(
        &'a self,
        check_id: &'a str,
        result: &'a str,
        evidence: &'a str,
        source: &'a str,
        phase: &'a str,
    ) -> Result<NewCheck<'a>, Error> {
        Ok(NewCheck {
            job: &self.packet.job,
            packet: &self.packet.id,
            check_id,
            result,
            evidence,
            source,
            phase,
            by_run: self.caller,
            after_run: self.judged_run()?,
            tree_hash: None,
        })
    }

    /// The packet's newest agent that has ended: the run whose work a check
    /// recorded now judges. The orchestrator and decisions do no work.
    fn judged_run(&self) -> Result<Option<i64>, Error> {
        let runs = self
            .store
            .runs_of_packet(&self.packet.job, &self.packet.id)?;
        Ok(runs
            .iter()
            .rev()
            .find(|run| {
                run.status != "running"
                    && run.step.is_none()
                    && run.purpose != super::run::ORCHESTRATION
            })
            .map(|run| run.run))
    }

    pub(super) fn set_status(&self, status: &str) -> Result<(), Error> {
        if self.store.transition_packet(&self.packet, status)? {
            return Ok(());
        }
        Err(self.packet.changed())
    }

    /// The variables a command check runs with.
    pub(super) fn command_env(&self) -> Vec<(String, String)> {
        let mut env = vec![(
            "SUPER_CODE_PACKET".to_owned(),
            self.dir.display().to_string(),
        )];
        if let Some(base) = &self.job.base {
            env.push(("SUPER_CODE_BASE".to_owned(), base.clone()));
        }
        env
    }

    /// Every result of the packet, oldest first.
    pub(super) fn latest_all(&self) -> Result<Vec<CheckRecord>, Error> {
        self.store.checks(&self.packet.job, &self.packet.id)
    }

    /// The latest result of each check, by check id.
    pub(super) fn latest(&self) -> Result<Vec<CheckRecord>, Error> {
        let mut latest: Vec<CheckRecord> = Vec::new();
        for record in self.store.checks(&self.packet.job, &self.packet.id)? {
            match latest
                .iter_mut()
                .find(|kept| kept.check_id == record.check_id)
            {
                Some(kept) => *kept = record,
                None => latest.push(record),
            }
        }
        Ok(latest)
    }
}

/// # Errors
/// [`Error::CheckRefused`], [`Error::NotDone`], the halts of the packet, and
/// the errors of the store and of stdout.
pub fn run(cwd: &Path, options: &CheckOptions) -> Result<(), Error> {
    let given = options.packet.as_ref().ok_or(Error::NoPacket)?;
    let store = options.store.open(cwd)?;
    let dir = fs::canonicalize(given).unwrap_or_else(|_| given.clone());
    let packet = store
        .packet_by_dir(&dir.display().to_string())?
        .ok_or_else(|| Error::PacketUnknown { dir: given.clone() })?;
    // Before start, ready and confirm can still change the checks under
    // the job lock. Once an owner starts, it uses its packet lock instead.
    let _preparation = if packet.run_id.is_none()
        && !matches!(options.action, Action::List | Action::Block { .. })
    {
        let project = project_of_packet(Path::new(&packet.dir)).ok_or(Error::NoPacket)?;
        Some(super::packets::JobPlace::of(&project, &packet.job)?.lock()?)
    } else {
        None
    };
    super::packets::require_confirmation(&store, &packet)?;
    if matches!(options.action, Action::Restore) {
        return validation::restore(&store, &packet);
    }
    let place = PacketPlace::open(store, packet)?;
    let _slot = place.check_slot(&options.action)?;
    match &options.action {
        Action::List => list(&place),
        Action::Restore => unreachable!("restore runs before validation is read"),
        Action::Repair(proposal) => repair::propose(&place, proposal),
        Action::Run { ids } => run::run_checks(&place, ids),
        Action::Pass { id, evidence } => pass(&place, id, evidence),
        Action::Fail { id, reason } => judge(&place, id, reason, Level::Negotiable),
        Action::Block { id, reason } => judge(&place, id, reason, Level::Must),
        Action::Done => run::done(&place),
        Action::Pattern {
            pattern,
            adds,
            step,
            reason,
        } => record_pattern(&place, pattern, adds, *step, reason),
    }
}

fn list(place: &PacketPlace) -> Result<(), Error> {
    let latest = place.latest()?;
    let lines: String = place
        .validation
        .checks()
        .map(|(level, check)| {
            let result = latest
                .iter()
                .find(|record| record.check_id == check.id)
                .map_or("-", |record| record.result.as_str());
            let kind = if check.run.is_some() {
                "run"
            } else {
                "observe"
            };
            let mut fields = vec![
                field("id", &check.id),
                field("level", level.as_str()),
                field("kind", kind),
                field("result", result),
                field("check", &check.check),
            ];
            if let Some(command) = &check.run {
                fields.push(field("run", command));
            }
            fields.join(" ") + "\n"
        })
        .collect();
    print_to_stdout(&lines)
}

fn refused(reason: String) -> Error {
    Error::CheckRefused { reason }
}

fn pass(place: &PacketPlace, id: &str, evidence: &str) -> Result<(), Error> {
    let _lock = place.packet.lock_current(&place.store)?;
    place.refuse_unless_working()?;
    place.refuse_unless_orchestrator()?;
    let (_, check) = place
        .validation
        .find(id)
        .ok_or_else(|| refused(format!("there is no check {id}")))?;
    if check.run.is_some() {
        return Err(refused(format!(
            "super-code runs this check: super-code check run {id}"
        )));
    }
    let evidence = evidence.trim();
    if !has_anchor(evidence) {
        return Err(refused(
            "the evidence names no place: give a path with its line, or a command and its output"
                .to_owned(),
        ));
    }
    let paths = paths_in(evidence);
    let relative: Vec<&String> = paths.iter().filter(|path| !path.starts_with('/')).collect();
    if !relative.is_empty() && !relative.iter().any(|path| place.tree.join(path).exists()) {
        return Err(refused(format!(
            "no path the evidence names exists in {}",
            place.tree.display()
        )));
    }
    place.record(id, "pass", evidence, "agent", "work")?;
    print_to_stdout(&format!("{id} pass recorded\n"))
}

/// `fail` for a negotiable and `block` for a must.
fn judge(place: &PacketPlace, id: &str, reason: &str, level: Level) -> Result<(), Error> {
    // A required block is a stop. Its database transaction has priority
    // even while another command holds the folder lock.
    let _lock = if level == Level::Negotiable {
        Some(place.packet.lock_current(&place.store)?)
    } else {
        None
    };
    place.refuse_unless_working()?;
    place.refuse_unless_orchestrator()?;
    let (found, _) = place
        .validation
        .find(id)
        .ok_or_else(|| refused(format!("there is no check {id}")))?;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(refused("give the reason it cannot be met".to_owned()));
    }
    match (level, found) {
        (Level::Negotiable, Level::Must) => {
            return Err(refused(format!(
                "{id} is a must: fix it, or block it if it cannot be met"
            )));
        }
        (Level::Must, Level::Negotiable) => {
            return Err(refused(format!(
                "{id} is a negotiable: record it with `super-code check fail {id}`; it cannot stop the job"
            )));
        }
        _ => {}
    }
    match level {
        Level::Negotiable => {
            place.record(id, "fail", reason, "agent", "work")?;
            print_to_stdout(&format!("{id} not met, recorded. Carry on.\n"))
        }
        Level::Must => run::block(place, id, reason, "the orchestrator"),
    }
}
