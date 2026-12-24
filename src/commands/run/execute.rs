//! Provides the handoff from a plan to a vendor, to support reliable recovery
//! so that every post-registration failure reaches the same recorder.

use std::io::Write;

use super::recorder::{self, Recorder};
use super::{
    CLEAN_ORCHESTRATION, Finished, ORCHESTRATION, Output, Plan, detached, limits, plan, pump,
    this_binary,
};
use crate::commands::profile;
use crate::error::Error;
use crate::halt;
use crate::skills::{self, SkillsError};
use crate::store::{NewRun, Store};
use crate::vendors::event::Event;
use crate::vendors::probe::find_on_path;
use crate::vendors::{AnswerSchema, Invocation, PROMPT_SLOT, PromptVia, Request};

/// One settled run with its prompt and how it reports.
pub(in crate::commands) struct Execution<'a> {
    pub(in crate::commands) store: &'a Store,
    pub(in crate::commands) plan: Plan,
    pub(in crate::commands) prompt: String,
    pub(in crate::commands) allow_inexact: bool,
    pub(in crate::commands) output: Output,
    pub(in crate::commands) timeout_seconds: Option<u64>,
    pub(in crate::commands) resumed_from: Option<i64>,
    pub(in crate::commands) answer_schema: Option<AnswerSchema<'a>>,
    pub(in crate::commands) prompt_fit: Option<serde_json::Value>,
}

/// Use the same resolved facts for admission, the started event and the vendor.
struct Prepared {
    invocation: Invocation,
    command: Vec<String>,
    cwd: String,
    inexact: Option<String>,
    skills_version: Option<String>,
    skill_files: Option<(String, Vec<String>)>,
}

/// Checks the plan, fetches its skills, records the run and drives the vendor
/// to the end.
///
/// # Errors
/// [`Error::Refused`] when the vendor cannot run the model and effort exactly,
/// [`Error::Skills`], [`Error::NotInstalled`], [`Error::Spawn`], the errors of
/// the store, and [`Error::Stdout`].
pub(in crate::commands) fn execute(mut execution: Execution<'_>) -> Result<Finished, Error> {
    let store = execution.store;
    halt::refuse_if_open(store)?;
    let mut prepared = prepare(&mut execution)?;
    let run = register(&execution, &prepared)?;
    let mut progress = pump::Progress::new(&execution.plan, prepared.skill_files.take());
    let finished = prepared
        .record(execution, run, &mut progress)
        .inspect_err(|error| {
            store.note_loss_with_outcome(
                run,
                error,
                &progress.billed(),
                progress.unconfirmed_vendor,
            );
        })?;
    match finished.halted {
        Some(halt) => Err(Error::Halted {
            code: halt.code,
            message: halt.message,
        }),
        None => Ok(finished),
    }
}

fn prepare(execution: &mut Execution<'_>) -> Result<Prepared, Error> {
    let plan = &execution.plan;
    let request = Request {
        model: Some(&plan.model),
        effort: Some(plan.effort),
        cwd: &plan.cwd,
        session: plan.session.as_deref(),
        answer_schema: execution.answer_schema,
        no_subagents: plan.is_helper()
            || plan.is_validation_review()
            || plan.job.is_some()
            || halt::calling_run().is_some()
            || [ORCHESTRATION, CLEAN_ORCHESTRATION].contains(&plan.purpose.as_str()),
    };

    let inexact = match plan.vendor.check(&request) {
        Ok(()) => None,
        Err(refusal) if execution.allow_inexact => Some(refusal.reason()),
        Err(refusal) => return Err(Error::Refused(refusal)),
    };
    if let Some(reason) = &inexact {
        // The reason is also in the run's record, so a stderr that cannot be
        // written to loses nothing.
        let _ = writeln!(std::io::stderr(), "warning: {reason}; running anyway");
    }

    let facts = plan.vendor.facts();
    if find_on_path(facts.binary).is_none() {
        return Err(Error::NotInstalled {
            binary: facts.binary,
            title: facts.title,
        });
    }

    // A resumed session has read its skills; only a new one is handed them.
    let ingested = match plan.session {
        Some(_) => None,
        None => skills::ingest(&plan.cwd, &plan.skills)
            .map_err(|error| no_skills(execution.store, plan, error))?,
    };
    if let Some(skills) = &ingested {
        let preface = if execution.answer_schema.is_some() {
            skills.inline()?
        } else if plan.skills_from.starts_with("concern:") {
            skills.inspection()?
        } else {
            skills.preface()
        };
        execution.prompt.insert_str(0, &preface);
    }
    let skill_files = ingested
        .as_ref()
        .map(|ingested| (ingested.dir.display().to_string(), ingested.skills.clone()));
    let skills_version = ingested
        .map(|ingested| ingested.version)
        .or(plan.skills_version.clone());

    let invocation = plan.vendor.invocation(&request);
    let mut command = vec![facts.binary.to_owned()];
    command.extend(invocation.args.iter().cloned());
    Ok(Prepared {
        invocation,
        command,
        cwd: plan.cwd.display().to_string(),
        inexact,
        skills_version,
        skill_files,
    })
}

fn register(execution: &Execution<'_>, prepared: &Prepared) -> Result<i64, Error> {
    let plan = &execution.plan;
    let store = execution.store;
    // Recheck admission after fitting the prompt and fetching skills. A
    // worker may have entered or finished this packet in the meantime.
    let _admission = limits::admit(store, plan, execution.resumed_from)?;
    let packet = &plan.packet;
    store.register_run(
        &NewRun {
            purpose: &plan.purpose,
            label: plan.label.as_deref(),
            config: &plan.config,
            config_file: &plan.config_file,
            overridden: plan.overridden.clone(),
            skills: &plan.skills,
            skills_version: prepared.skills_version.as_deref(),
            vendor: plan.vendor.name().as_str(),
            model: &plan.model,
            effort: plan.effort.as_str(),
            inexact: prepared.inexact.as_deref(),
            prompt: &execution.prompt,
            cwd: &prepared.cwd,
            command: &prepared.command,
            session: plan.session.as_deref(),
            resumed_from: execution.resumed_from,
            parent: halt::calling_run(),
            job: packet
                .as_ref()
                .map(|packet| packet.job.as_str())
                .or(plan.job.as_deref()),
            packet: packet.as_ref().map(|packet| packet.id.as_str()),
            step: plan.step.as_deref(),
            skills_from: &plan.skills_from,
            role: plan.role.as_deref(),
            why: plan.why.as_deref(),
        },
        packet.as_ref().filter(|_| plan.packet_owner.is_some()),
        plan.generation,
    )
}

impl Prepared {
    fn record(
        self,
        execution: Execution<'_>,
        run: i64,
        progress: &mut pump::Progress,
    ) -> Result<Finished, Error> {
        let Execution {
            store,
            plan,
            prompt,
            ..
        } = execution;
        if let Some(titles) = plan.skills_from.strip_prefix("concern:")
            && let Some(job) = &plan.job
        {
            crate::commands::packets::clean::begin_inspection(store, job, run, titles)?;
        }
        let facts = plan.vendor.facts();
        let Prepared {
            invocation,
            command,
            cwd,
            inexact,
            skills_version,
            ..
        } = self;
        // The first new agent of a packet started after a step-up was told takes it:
        // a resume is rung 1 of the ladder, below every step-up.
        if let Some(packet) = &plan.packet
            && plan.step.is_none()
            && plan.purpose != ORCHESTRATION
            && execution.resumed_from.is_none()
        {
            store.take_step_up(&packet.job, &packet.id, run)?;
        }
        progress.cost_before = match &plan.session {
            Some(session) if facts.cost_is_session_total => {
                let before = recorder::session_cost(store, execution.resumed_from, session)?;
                Some((session.clone(), before))
            }
            _ => None,
        };
        let recorder = Recorder {
            store,
            run,
            output: execution.output,
            started: std::time::Instant::now(),
            recovering_worker: plan.recovering_worker,
        };
        recorder.emit(&Event::Started {
            run,
            purpose: plan.purpose.clone(),
            label: plan.label.clone(),
            config: plan.config.clone(),
            config_file: plan.config_file.clone(),
            vendor: plan.vendor.name().as_str(),
            model: plan.model.clone(),
            effort: plan.effort,
            overridden: plan.overridden.clone(),
            skills: plan.skills.clone(),
            skills_version,
            cwd,
            command,
            resumed_from: execution.resumed_from,
            inexact,
            prompt_fit: execution.prompt_fit.map(Box::new),
        })?;

        let mut args = invocation.args;
        let stdin = match invocation.prompt_via {
            PromptVia::Stdin => Some(prompt),
            PromptVia::Argument(index) => {
                args[index] = args[index].replace(PROMPT_SLOT, &prompt);
                None
            }
        };
        let mut env_set = environment(store, run, &plan)?;
        detached::inherit(plan.generation, &mut env_set);
        let launch = pump::Launch {
            binary: facts.binary,
            args,
            cwd: &plan.cwd,
            stdin,
            env_remove: invocation.env_remove,
            env_set,
            timeout_seconds: execution.timeout_seconds,
            job: plan.job.as_deref(),
            packet: plan.packet.as_ref().map(|p| p.id.as_str()),
        };
        pump::run_to_end(&launch, progress, &recorder)
    }
}

/// What the agent and every tool it starts are told: its own run, so a run it
/// starts names it as parent; the database and project, so they all record in
/// one place; and the job and packet it works for.
fn environment(store: &Store, run: i64, plan: &Plan) -> Result<Vec<(String, String)>, Error> {
    let mut set = vec![(halt::RUN_VARIABLE.to_owned(), run.to_string())];
    if plan.is_helper() {
        set.push((super::HELPER_VARIABLE.into(), run.to_string()));
    }
    if plan.is_validation_review() {
        set.push((super::REVIEW_VARIABLE.into(), run.to_string()));
    }
    set.push((profile::VARIABLE.to_owned(), plan.config.clone()));
    for (name, value) in store.child_environment() {
        set.push((name.to_owned(), value));
    }
    if let Some(job) = &plan.job {
        set.push((plan::JOB_VARIABLE.to_owned(), job.clone()));
    }
    if let Some(packet) = &plan.packet {
        set.push((plan::PACKET_VARIABLE.to_owned(), packet.dir.clone()));
    }
    // Delegate through this build even when another version is installed.
    let (_, path) = this_binary()?;
    set.push(("PATH".to_owned(), path.to_string_lossy().into_owned()));
    Ok(set)
}

/// A skill that cannot be had is a fault of the workflow, not of the work: the
/// config names something the library does not give. In a job that is a halt,
/// so every agent of the job stops; a run of no job only refuses, and leaves
/// nothing to clear.
fn no_skills(store: &Store, plan: &Plan, error: SkillsError) -> Error {
    let Some(job) = plan.job.as_deref() else {
        return error.into();
    };
    let code = match error {
        SkillsError::UnknownSkill { .. } | SkillsError::NotInstalled { .. } => halt::SKILL_MISSING,
        _ => halt::SKILLS_FAILED,
    };
    let message = error.to_string();
    let Some(generation) = plan.generation else {
        return halt::raise(store, code, &message);
    };
    match store.halt_launch(job, generation, code, &message, halt::calling_run()) {
        Ok(()) => Error::Halted {
            code: code.to_owned(),
            message,
        },
        Err(error) => error,
    }
}
