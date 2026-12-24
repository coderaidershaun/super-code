//! Provides detached packet launches, to support parallel work so that each confirmed
//! assignment has a single recorded owner.

mod owner;
mod wait;

use std::fs;
use std::path::Path;

use serde_json::json;

use super::screen::{Setup, job_hash, recorded_setup};
use super::{JobPlace, job_error, packets_of};
use crate::commands::orchestration::checked_table;
use crate::commands::run::packet_work;
use crate::commands::stdout::print_to_stdout;
use crate::config::orchestration::Confirm;
use crate::config::policy;
use crate::error::Error;
use crate::halt;
use crate::packets::{FITTED_FILE, VALIDATION_FILE, git};
use crate::store::{JobField, PacketField, PacketRecord, Session, Store};
use owner::start_one;
pub(in crate::commands) use wait::settled_status;
pub(super) use wait::{is_working, stop, wait};

/// The branch checked out when the job started, kept in the job folder.
pub(super) const START_BRANCH_FILE: &str = "start-branch.txt";
/// The statuses of a packet whose orchestrator ended before `check done`
/// accepted its work: its run completed all the same, or it failed.
const UNFINISHED: [&str; 3] = ["unfinished", "failed", "paused"];
/// The most orchestrators one packet is given: its first, and one more when
/// that one ended unfinished, since a vendor's fault is often gone by then.
pub(in crate::commands) const ATTEMPTS: usize = 2;
/// The checks before anything starts: no halt, a job made ready (and
/// confirmed, where the table asks the person) whose files, models and
/// policy still match, every validation file as recorded, and a git repository.
fn refuse_unless_startable(
    place: &JobPlace,
    store: &Store,
    packets: &[PacketRecord],
    config: &str,
    retry: bool,
) -> Result<(), Error> {
    halt::refuse_if_open(store)?;
    if let Some(reason) = store.run_stop(&place.job, None, 0, None)? {
        return Err(job_error(&place.job, reason.reason()));
    }
    let asked = checked_table(&place.project, store)?.confirm == Confirm::Person;
    let again = match (retry, asked) {
        (true, _) => "restore the reviewed setup or start a new job".to_owned(),
        (false, true) => format!(
            "run `super-code packets ready {}`, show the person the new screen and confirm again",
            place.job
        ),
        (false, false) => format!("run `super-code packets ready {}` again", place.job),
    };
    let job = store.job(&place.job)?;
    let confirmed = job.as_ref().and_then(|job| job.confirmed_hash.clone());
    let Some(confirmed) = confirmed else {
        let problem = match asked {
            true => "it is not confirmed; the person confirms it first".to_owned(),
            false => format!(
                "it is not ready; run `super-code packets ready {}` first",
                place.job
            ),
        };
        return Err(job_error(&place.job, &problem));
    };
    if !retry && job.is_some_and(|job| job.status != "confirmed") {
        return Err(job_error(&place.job, "it has started already"));
    }
    for packet in packets {
        let validation = Path::new(&packet.dir).join(VALIDATION_FILE);
        if !validation.is_file() || !Path::new(&packet.dir).join(FITTED_FILE).is_file() {
            let message = format!("packet {} lacks a file it was made ready with", packet.dir);
            return Err(halt::raise(store, "packet-missing", &message));
        }
        super::confirmed_validation(store, packet)?;
    }
    if job_hash(place, packets) != confirmed {
        return Err(job_error(
            &place.job,
            &format!("its files changed since `packets ready` showed them; {again}"),
        ));
    }
    let setup = Setup::read(&place.project, config)?;
    if setup.lines.join("\n") + "\n" != recorded_setup(place) {
        return Err(job_error(
            &place.job,
            &format!(
                "the models or the policy changed since `packets ready` showed them, or this \
                 start names another config; {again}"
            ),
        ));
    }
    // Pin delivery only after validating the complete, confirmed setup. A
    // failed attempt to prepare a different profile cannot grant a merge.
    store.set_job(&place.job, JobField::ApplyMode, &setup.delivery.as_str())?;
    if !retry {
        git::ensure_repository(&place.project)
            .map_err(|error| job_error(&place.job, &error.to_string()))?;
    }
    Ok(())
}

/// A paused call can take several continuations to complete one attempt.
pub(in crate::commands) fn attempts(runs: &[Session], packet: &PacketRecord) -> usize {
    packet_work(runs, &packet.id).attempts
}

/// The packets to start once more: those whose orchestrator ended unfinished,
/// in a job whose orchestrators have all ended and that was not stopped.
///
/// # Errors
/// [`Error::Job`] when one of them has had its last orchestrator.
fn unfinished(
    place: &JobPlace,
    store: &Store,
    packets: &[PacketRecord],
) -> Result<Vec<String>, Error> {
    let runs = store.sessions(&place.job)?;
    let mut again = Vec::new();
    let mut exhausted = None;
    for packet in packets {
        if !UNFINISHED.contains(&packet.status.as_str()) {
            continue;
        }
        if packet.status != "paused" && attempts(&runs, packet) >= ATTEMPTS {
            exhausted.get_or_insert(&packet.id);
            continue;
        }
        again.push(packet.id.clone());
    }
    if again.is_empty()
        && let Some(id) = exhausted
        && !packets.iter().any(|p| p.status == "confirmed")
    {
        let problem =
            format!("{id} has had {ATTEMPTS} orchestrators and neither finished; tell the person");
        return Err(job_error(&place.job, &problem));
    }
    Ok(again)
}

struct Launch<'a> {
    config: &'a str,
    policy: &'a str,
    fresh: bool,
}

/// # Errors
/// The refusals and halts of [`refuse_unless_startable`], and the errors of
/// starting the runs.
pub(super) fn start(
    place: &JobPlace,
    store: &Store,
    config: &str,
    fresh: bool,
) -> Result<(), Error> {
    let _lock = place.lock_work(store)?;
    let packets = packets_of(place, store)?;
    let prior = store
        .job(&place.job)?
        .ok_or_else(|| job_error(&place.job, "no such job"))?;
    // Finish the first launch before spending any retry. An earlier
    // waiter may already have settled an owner that ran to completion.
    // The job becomes running just before the first spawn. A killed
    // launcher can leave every packet confirmed and no run ID yet.
    let partial = packets.iter().any(|p| p.status == "confirmed")
        && (prior.status == "running"
            || (prior.status == "confirmed" && packets.iter().any(|p| p.run_id.is_some())));
    let again = if partial
        || !matches!(
            prior.status.as_str(),
            "ended" | "merged" | "running" | "confirmed"
        ) {
        Vec::new()
    } else {
        unfinished(place, store, &packets)?
    };
    refuse_unless_startable(place, store, &packets, config, partial || !again.is_empty())?;
    if again.is_empty()
        && !packets
            .iter()
            .any(|p| p.status == "confirmed" && p.run_id.is_none())
    {
        return Err(job_error(&place.job, "no packet is waiting to start"));
    }
    let policy = policy::text(&place.project);
    // What the job is orchestrated by, kept so jobs can be compared by it.
    let policy_hash = crate::packets::sha256(policy.as_bytes());
    store.keep_policy(&policy_hash, &policy)?;
    store.set_job(&place.job, JobField::PolicyHash, &policy_hash)?;
    let table = fs::read(crate::config::orchestration::path(&place.project)).unwrap_or_default();
    store.set_job(
        &place.job,
        JobField::TableHash,
        &crate::packets::sha256(&table),
    )?;
    // Its .gitignore keeps the job folders and the store out of the base.
    let folder = place.project.join(crate::config::FOLDER);
    crate::config::ensure_folder(&folder).map_err(|source| Error::Io {
        path: folder,
        source,
    })?;
    let worktree_failed =
        |error: git::GitError| halt::raise(store, "worktree-failed", &error.to_string());
    let top = git::top(&place.project).map_err(worktree_failed)?;
    // An earlier start that failed half way made the base already; the
    // orchestrators it did start work from it, so the others must too.
    let earlier = store.job(&place.job)?.and_then(|job| job.base);
    let base = match earlier {
        Some(base) => base,
        None => {
            let _checkout = place.checkout_lock(store)?;
            let message = format!("super-code: the base of job {}", place.job);
            let base = git::snapshot(&top, &message).map_err(worktree_failed)?;
            // The branch the result is committed onto at the end; none when
            // the person had no branch checked out.
            let branch =
                git::git(&place.project, &["symbolic-ref", "-q", "HEAD"]).unwrap_or_default();
            let path = place.dir.join(START_BRANCH_FILE);
            fs::write(&path, format!("{branch}\n")).map_err(|source| Error::Io { path, source })?;
            // Record the exact snapshot before publishing its Git ref. A
            // restarted launcher can complete either side of this write.
            store.set_job(&place.job, JobField::Base, &base)?;
            base
        }
    };
    let base_ref = format!("refs/super-code/{}/base", place.job);
    if git::git(&top, &["rev-parse", "--verify", "-q", &base_ref])
        .as_ref()
        .ok()
        != Some(&base)
    {
        // An empty expected value makes Git refuse any unrelated ref.
        git::git(&top, &["update-ref", &base_ref, &base, ""]).map_err(worktree_failed)?;
    }
    if !store.transition_job(&place.job, &prior.status, "running")? {
        return Err(job_error(&place.job, "its status changed during startup"));
    }
    let started = start_each(
        place,
        store,
        (&packets, &again),
        &Launch {
            config,
            policy: &policy,
            fresh,
        },
        &top,
        &base,
    );
    if started.is_err() {
        // The job can be started again once the cause is gone: the packets
        // that did start are left out of that start.
        // A previous partial merge cannot cover any new owners that
        // registered before a later launch failed.
        let reopen = if prior.status == "merged" {
            "ended"
        } else {
            &prior.status
        };
        store.transition_job(&place.job, "running", reopen)?;
    }
    print_to_stdout(&started?)
}

/// Starts the orchestrator of each packet not yet started, and of each in
/// `again`, in its own worktree, and returns one JSON line for each packet.
fn start_each(
    place: &JobPlace,
    store: &Store,
    (packets, again): (&[PacketRecord], &[String]),
    launch: &Launch<'_>,
    top: &Path,
    base: &str,
) -> Result<String, Error> {
    let inside = place
        .project
        .strip_prefix(top)
        .unwrap_or(Path::new(""))
        .to_path_buf();
    let mut lines = String::new();
    for packet in packets {
        halt::refuse_if_open(store)?;
        if store
            .job(&place.job)?
            .is_none_or(|job| job.status != "running")
        {
            return Err(job_error(&place.job, "it stopped during startup"));
        }
        let is_again = again.contains(&packet.id);
        if !is_again && (packet.status != "confirmed" || packet.run_id.is_some()) {
            // A packet-only block can precede even the first launch. Preserve
            // its empty owner and checkout while starting eligible siblings.
            let row = json!({"packet": packet.id, "run": packet.run_id, "tree": packet.tree});
            lines.push_str(&row.to_string());
            lines.push('\n');
            continue;
        }
        let worktree = match &packet.tree {
            Some(previous) => git::top(Path::new(previous))
                .map_err(|error| super::merge::worktree_failed(store, &error))?,
            None => git::trees_root(top).join(&place.job).join(&packet.id),
        };
        let branch = format!("super-code/{}/{}", place.job, packet.id);
        super::artefacts::open(place, store, top, &worktree, &packet.id, base)?;
        store.set_packet(&packet.job, &packet.id, PacketField::Branch, &branch)?;
        let tree = match inside.as_os_str().is_empty() {
            true => worktree,
            false => worktree.join(&inside),
        };
        let run = start_one(place, store, packet, &tree, launch, base)?;
        lines.push_str(&json!({"packet": packet.id, "run": run, "tree": tree}).to_string());
        lines.push('\n');
    }
    Ok(lines)
}
