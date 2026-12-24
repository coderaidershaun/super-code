//! Provides stable assignments and code-lead launches, to support parallel jobs
//! so that reconnecting a master only starts work that has no owner.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::json;

use super::refuse;
use super::stage::{Stage, remaining_work};
use crate::commands::config::configs_of;
use crate::commands::packets::{JobPlace, job_error};
use crate::commands::run::{Checkpoint, Detached, PLAN, require_idle, save_bytes, this_binary};
use crate::commands::stdout::print_line_to_stdout;
use crate::commands::{links, profile, start};
use crate::error::Error;
use crate::halt;
use crate::packets::job_dir;
use crate::store::{Assignment, Master, Session, Store};

fn io(path: &Path) -> impl Fn(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_owned(),
        source,
    }
}

pub(super) fn add(store: &Store, group: &Master, assignment: &Assignment) -> Result<(), Error> {
    halt::refuse_if_open(store)?;
    // Reading the assignment can span a complete stop and release.
    check_command(store, group, "assignment")?;
    let cwd = Path::new(&group.root);
    let master = assignment.master;
    let jobs = job_dir(cwd, "");
    links::check_destination(cwd, &jobs)?;
    fs::create_dir_all(&jobs).map_err(io(&jobs))?;
    let _lock = Checkpoint::lock(&jobs)?;
    let existing = store
        .assignments(master)?
        .into_iter()
        .find(|(_, prior)| prior.label == assignment.label);
    let job = if let Some((id, prior)) = existing {
        if prior != *assignment {
            return Err(refuse(format!(
                "{} already belongs to job {id} with another request or profile. Inspect `super-code master resume {master}`",
                assignment.label
            )));
        }
        id
    } else {
        configs_of(cwd)?.resolve(&assignment.config, start::LEAD)?;
        let dir = start::create_job(cwd, store, |id, path| {
            let claim = store.assign_job_if_current(id, path, assignment, group);
            // The allocator has just reserved this directory. Remove only
            // an unclaimed, empty reservation after a refused admission.
            if matches!(claim, Err(Error::CheckRefused { .. })) && store.job(id)?.is_none() {
                fs::remove_dir(path).map_err(io(Path::new(path)))?;
            }
            claim
        })?;
        crate::packets::job_of_dir(&dir).ok_or_else(|| refuse("expected a numbered job folder"))?
    };
    let place = JobPlace::of(cwd, &job)?;
    let _job = place.lock()?;
    check_command(store, group, "assignment")?;
    prepare_files(&place, store, assignment)?;
    print_line_to_stdout(
        &json!({
            "master":master,"job":job,"label":assignment.label,"config":assignment.config,
            "dir":place.dir,"next":format!("super-code master launch {master}")
        })
        .to_string(),
    )
}

/// The claim can commit before the local files reach disk. Rebuild only
/// missing inputs, and only while this is still an unstarted assignment.
fn prepare_files(place: &JobPlace, store: &Store, assignment: &Assignment) -> Result<(), Error> {
    let job = &place.job;
    links::check_destination(&place.project, &place.dir)?;
    let record = store
        .job(job)?
        .ok_or_else(|| job_error(job, "the assignment has no job"))?;
    if Path::new(&record.dir) != place.dir {
        return Err(job_error(job, "the assignment belongs to another checkout"));
    }
    if profile::read(&place.dir)?.is_none() {
        profile::remember(&place.dir, &assignment.config)?;
    }
    profile::selected(store, &place.project, &place.dir, Some(&assignment.config))?;
    if record.status != "written" || record.base.is_some() {
        return Ok(());
    }
    let path = place.dir.join("prompt.md");
    let saved = format!("{}\n", assignment.request);
    match fs::read_to_string(&path) {
        Ok(text) if text == saved => {}
        Ok(_) => {
            return Err(job_error(
                job,
                "prompt.md differs from the saved assignment. Inspect the original with `super-code master resume`",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            save_bytes(&path, saved.as_bytes())?
        }
        Err(error) => return Err(io(&path)(error)),
    }
    Ok(())
}

pub(super) fn launch(
    store: &Store,
    group: &Master,
    retry: Option<&str>,
    fresh: bool,
    instruction: Option<&str>,
) -> Result<(), Error> {
    let jobs = store.assignments(group.id)?;
    if jobs.is_empty() {
        return Err(refuse(format!(
            "master {} has no jobs. Add an assignment first",
            group.id
        )));
    }
    if let Some(id) = retry
        && !jobs.iter().any(|(job, _)| job == id)
    {
        return Err(refuse(format!(
            "job {id} does not belong to master {}",
            group.id
        )));
    }
    store.close_abandoned_runs()?;
    let mut failures = Vec::new();
    for (id, assignment) in jobs {
        if retry.is_some_and(|requested| requested != id) {
            continue;
        }
        if retry.is_none()
            && store
                .sessions(&id)?
                .iter()
                .any(|run| run.step.as_deref() == Some(PLAN))
        {
            continue;
        }
        halt::refuse_if_open(store)?;
        match store.require_job_slot(&id) {
            Ok(()) => {}
            Err(Error::MasterLimit { .. }) if retry.is_none() => break,
            Err(error) => return Err(error),
        }
        let start = || {
            let place = JobPlace::of(Path::new(&group.root), &id)?;
            let lock = place.lock()?;
            check_generation(store, group)?;
            prepare_files(&place, store, &assignment)?;
            let work = lead_turn(&place, store, assignment, retry.is_some(), instruction)?;
            if let Some((pending, previous)) = work {
                spawn(store, &place, &pending, previous.as_ref(), fresh, lock)?;
            }
            Ok::<(), Error>(())
        };
        if let Err(error) = start() {
            // A missing provider or local file should leave other assignments
            // free to start. Project-level holds and store failures stop all.
            if retry.is_some()
                || matches!(
                    error,
                    Error::Halted { .. }
                        | Error::Store { .. }
                        | Error::Database { .. }
                        | Error::StoreUnreachable { .. }
                )
            {
                return Err(error);
            }
            check_generation(store, group)?;
            halt::refuse_if_open(store)?;
            failures.push(format!("job {id} ({error})"));
        }
    }
    if !failures.is_empty() {
        return Err(refuse(format!(
            "master {} could not start {}. Fix these jobs and repeat `super-code master launch {}`",
            group.id,
            failures.join(", "),
            group.id
        )));
    }
    Ok(())
}

fn check_generation(store: &Store, group: &Master) -> Result<(), Error> {
    check_command(store, group, "launch")
}

fn check_command(store: &Store, group: &Master, action: &str) -> Result<(), Error> {
    let current = super::load(store, Path::new(&group.root), group.id)?;
    if current.stopped || current.generation != group.generation {
        return Err(refuse(format!(
            "master {} was paused during {action}. Inspect `super-code master status {}`",
            group.id, group.id
        )));
    }
    Ok(())
}

fn lead_turn(
    place: &JobPlace,
    store: &Store,
    assignment: Assignment,
    retry: bool,
    instruction: Option<&str>,
) -> Result<Option<(Checkpoint, Option<Session>)>, Error> {
    let job = &place.job;
    let record = store
        .job(job)?
        .ok_or_else(|| job_error(job, "no such job"))?;
    if !super::can_supervise(&record.status) {
        return if retry {
            Err(job_error(
                job,
                "supervision has ended. Inspect the job with `super-code resume`",
            ))
        } else {
            Ok(None)
        };
    }
    // A detached recorder can still be fetching skills after its launcher
    // died. Replace the saved request under the same lock used by admission.
    let folder = place.dir.join(PLAN);
    links::check_destination(&place.project, &folder)?;
    fs::create_dir_all(&folder).map_err(io(&folder))?;
    let _claim = Checkpoint::lock(&folder)?;
    if instruction.is_some() && (record.status != "written" || record.base.is_some()) {
        return Err(job_error(
            job,
            "revisions are closed after confirmation. Preserve the approved checks",
        ));
    }
    require_idle(store, job)?;
    let sessions = store.sessions(job)?;
    if super::check_packets(&record.status)
        && remaining_work(&record.status, &store.packets(job)?, &sessions) == Some(Stage::Blocked)
    {
        if !retry {
            return Ok(None);
        }
        return Err(job_error(
            job,
            "all remaining packets are blocked or out of attempts. Inspect the job with `super-code resume`",
        ));
    }
    let previous = sessions
        .into_iter()
        .rfind(|run| run.step.as_deref() == Some(PLAN));
    if previous.is_some() && !retry {
        return Ok(None);
    }
    let mut prompt = format!(
        "{}\n\nMaster {}. Job {job}. Job folder: {}\n\nAssignment\n{}\n",
        include_str!("planner.md").trim_end(),
        assignment.master,
        place.dir.display(),
        assignment.request,
    );
    let launch = crate::store::place::new_identity(&folder)?;
    if record.status == "written" {
        super::revisions::prepare(&place.dir, &launch, instruction, &mut prompt)?;
    }
    let pending = Checkpoint {
        job: job.clone(),
        name: PLAN.to_owned(),
        label: assignment.label,
        config: assignment.config,
        project: place.project.clone(),
        purpose: start::LEAD.to_owned(),
        prompt,
        after: 0,
        launch: Some(launch),
    };
    pending.save(&folder)?;
    Ok(Some((pending, previous)))
}

fn spawn(
    store: &Store,
    place: &JobPlace,
    pending: &Checkpoint,
    previous: Option<&Session>,
    fresh: bool,
    lock: fs::File,
) -> Result<(), Error> {
    let (binary, path) = this_binary()?;
    let mut command = Command::new(binary);
    command.env(
        crate::commands::run::LEAD_LAUNCH,
        pending
            .launch
            .as_deref()
            .ok_or_else(|| job_error(&place.job, "missing code-lead launch number"))?,
    );
    command.args(["run", "--checkpoint-after", "0"]);
    let mut prompt = pending.prompt.clone();
    if let Some(prior) = previous {
        command.arg("--resume").arg(prior.run.to_string());
        if fresh {
            command.arg("--fresh");
        }
        prompt.push_str(&format!("\nResume supervision after run {}. Run `super-code resume {}` first. Read the prior report and `super-code inbox --peek {} --all`. Keep all finished work and confirm any time-sensitive directions with the master.\n", prior.run, place.job, prior.run));
    } else {
        command.args([
            "--purpose",
            start::LEAD,
            "--step",
            PLAN,
            "--config",
            &pending.config,
        ]);
    }
    let folder = place.dir.join(PLAN);
    let file = folder.join("prompt.md");
    save_bytes(&file, prompt.as_bytes())?;
    command
        .arg(format!("--label={}", pending.label))
        .arg("--prompt-file")
        .arg(&file)
        .args(["--fit-prompt", "append"])
        .current_dir(&place.project)
        .envs(store.child_environment())
        .env("SUPER_CODE_JOB", &place.job)
        .env_remove("SUPER_CODE_PACKET")
        .env_remove("SUPER_CODE_BASE")
        .env("PATH", path);
    let prior = previous.map(|run| run.run);
    Detached {
        job: &place.job,
        folder: &folder,
        agent: "the code-lead".to_owned(),
    }
    .start(store, &mut command, Some(lock), |pid| {
        let sessions = store.sessions(&place.job)?;
        Ok(pending
            .turns(&sessions)
            .last()
            .filter(|run| run.recorder_pid == i64::from(pid))
            .map(|s| s.run)
            .filter(|id| Some(*id) != prior))
    })?;
    Ok(())
}
