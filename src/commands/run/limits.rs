//! Provides admission rules for agents, to support parallel work so that writers cannot share a
//! checkout or bypass the configured limits.

use std::path::Path;

use super::{CLEAN_ORCHESTRATION, Checkpoint, ORCHESTRATION, Plan};
use crate::config::orchestration::Table;
use crate::error::Error;
use crate::halt;
use crate::store::{Session, Store};

/// The project's table, or the built-in one where it cannot be read.
fn table(cwd: &Path) -> Result<Table, Error> {
    Ok(Table::load(cwd).or_else(|_| Table::built_in())?)
}

/// Refuses more skills on `--skills` than the table allows one agent; a
/// purpose's own skills are the owner's choice and are not counted.
///
/// # Errors
/// [`Error::CheckRefused`], and the error of the built-in table.
pub(super) fn refuse_too_many_skills(cwd: &Path, skills: Option<&[String]>) -> Result<(), Error> {
    let given = skills.map_or(0, <[String]>::len);
    let most = table(cwd)?.skills_max();
    if given <= most {
        return Ok(());
    }
    Err(Error::CheckRefused {
        reason: format!(
            "--skills names {given} skills; at most {most} (skills_max of config-orchestration.yaml)"
        ),
    })
}

/// Serialize cleanup admission with other writers and the gate. Check the
/// whole assignment so a restarted owner cannot reset its run allowance.
pub(super) fn cleanup_writer(
    store: &Store,
    plan: &Plan,
    resume: Option<i64>,
) -> Result<Option<std::fs::File>, Error> {
    let Some(job) = &plan.job else {
        return Ok(None);
    };
    if plan.packet.is_some() || plan.step.is_some() {
        return Ok(None);
    }
    let Some(caller) = halt::calling_run() else {
        return Ok(None);
    };
    let sessions = store.sessions(job)?;
    let Some(owner) = clean_up_above(&sessions, caller) else {
        return Ok(None);
    };
    let record = store.job(job)?.ok_or_else(|| Error::CheckRefused {
        reason: format!("cleanup job {job} is missing"),
    })?;
    if record.status != "cleaning" || plan.purpose == CLEAN_ORCHESTRATION {
        return Err(Error::CheckRefused {
            reason: format!("only the active cleanup of job {job} starts its workers"),
        });
    }
    let dir = Path::new(&record.dir);
    let folder = dir.join("clean");
    let lock = Checkpoint::lock(&folder)?;
    store.close_abandoned_runs()?;
    let sessions = store.sessions(job)?;
    let pending = Checkpoint::cleanup(&folder, job, &sessions, Some(owner))?;
    super::step_work(&sessions, owner).require_checkout(&plan.cwd, resume)?;
    let workers = pending.workers(&sessions);
    if let Some(live) = workers.iter().find(|worker| worker.status == "running") {
        return Err(Error::CheckRefused {
            reason: format!(
                "run {} writes in the clean-up checkout already. Wait for it to finish",
                live.run
            ),
        });
    }
    let started = workers
        .iter()
        .filter(|worker| {
            worker.interruption.is_none()
                && worker.step.as_deref() != Some(crate::commands::decision::step::FIT_PROMPT)
        })
        .count();
    // The original project owns the cap, even in a different checkout.
    let most = table(dir.ancestors().nth(3).unwrap_or(&plan.cwd))?
        .clean()
        .max_runs;
    if started < most {
        return Ok(Some(lock));
    }
    Err(Error::CheckRefused {
        reason: format!(
            "the clean-up has started {started} runs, the most clean.max_runs allows; end the \
             concerns left as not done"
        ),
    })
}

/// A worker from a paused cleanup remains under the cleanup gate. A
/// follow-up belongs to its active owner, even after the first owner exits.
pub(super) fn require_cleanup_owner(store: &Store, job: &str, parent: i64) -> Result<(), Error> {
    let sessions = store.sessions(job)?;
    if clean_up_above(&sessions, parent).is_some()
        && halt::calling_run()
            .and_then(|id| clean_up_above(&sessions, id))
            .is_none()
    {
        return Err(Error::CheckRefused {
            reason: format!(
                "resume the worker from the active cleanup. Continue with `super-code clean {job}`"
            ),
        });
    }
    Ok(())
}

/// The clean-up orchestrator `run` is, or runs below, among `recent`.
pub(in crate::commands) fn clean_up_above(recent: &[Session], run: i64) -> Option<i64> {
    let mut at = Some(run);
    while let Some(id) = at {
        let record = recent.iter().find(|record| record.run == id)?;
        if record.purpose == CLEAN_ORCHESTRATION {
            return Some(id);
        }
        at = record.parent.filter(|parent| *parent < id);
    }
    None
}

/// A packet whose must is blocked, or whose request was stopped, starts
/// nothing; and a folder of a packet holds one writer at a time.
pub(super) fn refuse_if_packet_ended(
    store: &Store,
    plan: &Plan,
    resume: Option<i64>,
) -> Result<(), Error> {
    if plan.packet.is_none()
        && let Some(job) = &plan.job
        && let Some(stop) = store.run_stop(job, None, 0, None)?
    {
        return Err(Error::Job {
            job: job.clone(),
            problem: stop.reason().to_owned(),
        });
    }
    let Some(packet) = &plan.packet else {
        return Ok(());
    };
    crate::commands::packets::require_confirmation(store, packet)?;
    if let Some(previous) = plan.packet_owner {
        if plan.purpose != ORCHESTRATION
            || previous != packet.run_id.unwrap_or(0)
            || !matches!(
                packet.status.as_str(),
                "confirmed" | "unfinished" | "failed" | "paused"
            )
            || packet
                .tree
                .as_ref()
                .is_some_and(|tree| plan.cwd != Path::new(tree))
        {
            return Err(packet.changed());
        }
        return Ok(());
    }
    if !matches!(packet.status.as_str(), "confirmed" | "running") {
        return Err(Error::CheckRefused {
            reason: format!(
                "packet {} of job {} is {}; it starts nothing more",
                packet.id, packet.job, packet.status
            ),
        });
    }
    if plan.purpose == ORCHESTRATION
        || (plan.step.is_none()
            && (packet.run_id.is_none() || packet.tree.is_none())
            && store.master_for_job(&packet.job)?.is_some())
    {
        return Err(Error::CheckRefused {
            reason: format!(
                "only `super-code packets start {}` launches this packet's orchestrator and opens its checkout",
                packet.job
            ),
        });
    }
    store.close_abandoned_runs()?;
    let cwd = plan.cwd.display();
    let sessions = store.sessions(&packet.job)?;
    if let (Some(caller), Some(owner)) = (halt::calling_run(), packet.run_id)
        && caller != owner
        && !super::roster::attempt(&sessions, &packet.id, owner)
            .iter()
            .any(|r| r.run == caller)
    {
        return Err(packet.changed());
    }
    let packets = store.packets(&packet.job)?;
    crate::commands::packets::artefacts::require_writer(packet, &packets, &plan.cwd)?;
    for sibling in &packets {
        let continuing = resume.filter(|_| sibling.id == packet.id);
        super::packet_work(&sessions, &sibling.id).require_checkout(&plan.cwd, continuing)?;
    }
    let writer = sessions.into_iter().find(|run| {
        run.status == "running"
            && run.packet.is_some()
            && super::roster::overlaps(&plan.cwd, Path::new(&run.cwd))
            && Some(run.run) != packet.run_id
    });
    match writer {
        None => Ok(()),
        Some(run) => Err(Error::CheckRefused {
            reason: format!(
                "run {} writes in {cwd} already; give each parallel writer its own worktree \
                 with `super-code tree new`",
                run.run
            ),
        }),
    }
}

/// Keep the directory locked until the vendor exits. Readers share the
/// project, but a standalone helper asked to edit needs its own workspace.
pub(super) fn helper_workspace(cwd: &Path, plan: &Plan) -> Result<Option<std::fs::File>, Error> {
    if !plan.helper_writes() {
        return Ok(None);
    }
    let root = std::fs::canonicalize(cwd).map_err(|source| Error::Io {
        path: cwd.to_owned(),
        source,
    })?;
    let managed = crate::packets::git::trees_root(&root);
    let managed = managed.canonicalize().unwrap_or(managed);
    // Two subdirectories of one checkout share its Git index. A plain
    // scratch directory without a repository is its own workspace.
    let workspace = crate::packets::git::top(&plan.cwd).unwrap_or_else(|_| plan.cwd.clone());
    if super::roster::overlaps(&root, &workspace) || super::roster::overlaps(&managed, &workspace) {
        return Err(Error::CheckRefused {
            reason: "give the helper a separate workspace outside the project and its managed worktrees, or omit --write for read-only help".into(),
        });
    }
    let lock =
        crate::store::place::try_lock_folder(&workspace)?.ok_or_else(|| Error::CheckRefused {
            reason: format!(
                "the helper workspace {} is busy. Use a separate checkout",
                workspace.display()
            ),
        })?;
    Ok(Some(lock))
}

/// Hold the same packet generation from planning through final registration.
/// Prompt checks and skill ingestion can take longer than a change of owner.
pub(super) fn admit(
    store: &Store,
    plan: &Plan,
    resumed_from: Option<i64>,
) -> Result<Vec<std::fs::File>, Error> {
    // A dead recorder releases its workspace only once its vendor exits.
    // Packet workers already reconcile these records under their packet lock.
    if plan.helper_writes() || (plan.step.is_none() && plan.packet.is_none()) {
        store.close_abandoned_runs()?;
    }
    if plan.is_helper() {
        plan.require_helper_owner(store)?;
    }
    if let Some(after) = plan.checkpoint_after {
        return Ok(vec![Checkpoint::claim(store, plan, after, resumed_from)?]);
    }
    let Some(packet) = &plan.packet else {
        return Ok(cleanup_writer(store, plan, resumed_from)?
            .into_iter()
            .collect());
    };
    let mut locks = vec![packet.lock_current(store)?];
    if plan.packet_owner.is_none() {
        // Two packets can name the same external --cwd. Hold a shared
        // admission lock from the final writer check through registration.
        let job = Path::new(&packet.dir).parent().ok_or(Error::NoPacket)?;
        let folder = job.join("worktrees");
        std::fs::create_dir_all(&folder).map_err(|source| Error::Io {
            path: folder.clone(),
            source,
        })?;
        locks.push(crate::store::place::lock_folder(
            &folder,
            "writer registration",
        )?);
    }
    refuse_if_packet_ended(store, plan, resumed_from)?;
    Ok(locks)
}
