//! Provides the loop that turns a live vendor process into recorded events, to
//! support every vendor alike so that a run always ends with one result event.

use std::io::Write;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::child::{Next, VendorProcess};
use super::recorder::{Output, Recorder, Stopped};
use super::skill_reads::SkillReads;
use crate::error::Error;
use crate::store::OpenHalt;
use crate::vendors::Interruption;
use crate::vendors::event::{Event, Normaliser, Outcome, Status, Stream, Usage};

pub(super) struct Launch<'a> {
    pub(super) binary: &'static str,
    pub(super) args: Vec<String>,
    pub(super) cwd: &'a Path,
    pub(super) stdin: Option<String>,
    pub(super) env_remove: Vec<&'static str>,
    /// Variables set for the vendor and every tool it starts.
    pub(super) env_set: Vec<(String, String)>,
    pub(super) timeout_seconds: Option<u64>,
    pub(super) job: Option<&'a str>,
    pub(super) packet: Option<&'a str>,
}

/// How long the runs of a packet whose must is blocked may go on, so that its
/// orchestrator can end with the reason.
const BLOCK_GRACE_S: u64 = 60;

/// What the loop gathers while the vendor writes.
pub(super) struct Progress {
    normaliser: Box<dyn Normaliser>,
    outcome: Outcome,
    pub(super) cost_before: Option<(String, f64)>,
    pub(super) unconfirmed_vendor: Option<u32>,
    /// The session id already stored and announced.
    announced_session: Option<String>,
    native_count: usize,
    last_text: Option<String>,
    last_error: Option<String>,
    diagnostic_limit: Option<Interruption>,
    stderr_tail: Vec<String>,
    /// The tally of tokens last written to the run's row.
    turns_written: Option<Usage>,
    skill_reads: Option<SkillReads>,
}

const STDERR_TAIL_LINES: usize = 5;
const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// How often a live run looks for an open halt in the store.
const HALT_INTERVAL: Duration = Duration::from_secs(1);
/// The longest a timed-out run's queued lines are read for, so a vendor that
/// keeps writing cannot hold the stop off.
const DRAIN_MOST: Duration = Duration::from_secs(1);

impl Progress {
    /// Some providers include earlier turns. A local loss note and the
    /// normal closing transaction must both charge only this turn.
    pub(super) fn billed(&self) -> Outcome {
        let mut outcome = self.outcome.clone();
        if let Some((session, before)) = &self.cost_before
            && outcome.session_id.as_ref() == Some(session)
        {
            outcome.cost_usd = outcome.cost_usd.map(|cost| (cost - before).max(0.0));
        }
        outcome
    }

    /// Already-buffered events and TERM handlers may still supply the only
    /// session ID. The failed store must not be touched again while draining.
    fn recover_tail(&mut self, process: &mut VendorProcess) {
        let started = Instant::now();
        while started.elapsed() < DRAIN_MOST {
            let Ok(Next::Line(stream, line)) = process.next(POLL_INTERVAL) else {
                break;
            };
            if stream == Stream::Stdout
                && let Ok(json) = serde_json::from_str::<Value>(&line)
            {
                self.normaliser.read(&json, &mut self.outcome);
            }
        }
    }

    pub(super) fn new(plan: &super::Plan, skills: Option<(String, Vec<String>)>) -> Self {
        Self {
            normaliser: plan.vendor.normaliser(),
            outcome: Outcome {
                session_id: plan.session.clone(),
                ..Outcome::default()
            },
            cost_before: None,
            unconfirmed_vendor: None,
            announced_session: None,
            native_count: 0,
            last_text: None,
            last_error: None,
            diagnostic_limit: None,
            stderr_tail: Vec::new(),
            turns_written: None,
            skill_reads: skills
                .as_ref()
                .map(|(dir, skills)| SkillReads::new(dir, skills)),
        }
    }
}

/// Starts the vendor, records its stream to the end, and closes the run.
///
/// # Errors
/// [`Error::Spawn`] when
/// the vendor did not start, and the errors of the store and of stdout.
pub(super) fn run_to_end(
    launch: &Launch<'_>,
    progress: &mut Progress,
    recorder: &Recorder<'_>,
) -> Result<Finished, Error> {
    let interrupted = interrupt_flag()?;

    let started = Instant::now();
    let spawn = || {
        // Nested job workers have their own recorder and stop channel.
        // Silent decisions run inside their caller's command.
        if launch.job.is_some()
            && crate::halt::calling_run().is_some()
            && !matches!(recorder.output, Output::Silent)
        {
            crate::process::separate_recorder()?;
        }
        VendorProcess::spawn(
            launch.binary,
            &launch.args,
            launch.cwd,
            &launch.env_remove,
            &launch.env_set,
        )
    };
    let mut process = match spawn() {
        Ok(process) => process,
        Err(source) => {
            // The run's row exists already, so it is closed before the error leaves.
            let message = format!("failed to start `{}`: {source}", launch.binary);
            recorder.emit(&Event::Error { message })?;
            recorder.close(Status::Failed, None, progress.billed())?;
            return Err(Error::Spawn {
                binary: launch.binary,
                source,
            });
        }
    };

    let deadline = launch.timeout_seconds.map(|seconds| (seconds, started));
    let stopped = match pump(
        &mut process,
        progress,
        recorder,
        interrupted,
        deadline,
        launch,
    ) {
        Ok(stopped) => stopped,
        Err(error) => {
            let stop = process.stop();
            progress.recover_tail(&mut process);
            // Preserve the original storage error for the loss note. A live
            // group still owns the checkout until recovery confirms its exit.
            if let Err(failure) = stop {
                progress.unconfirmed_vendor = Some(process.id());
                let failure = anyhow::Error::new(failure);
                let _ = writeln!(std::io::stderr(), "warning: {failure:#}");
            }
            return Err(error);
        }
    };
    // A tool can outlive even a successful vendor and keep writing to the
    // checkout. Do not publish the result until its group has drained.
    process.stop()?;
    if stopped.is_some() {
        // A process can flush a session ID and partial answer while handling TERM.
        let draining = Instant::now();
        while draining.elapsed() < DRAIN_MOST {
            match process.next(POLL_INTERVAL)? {
                Next::Line(stream, line) => {
                    if let Err(error) = read_line(stream, &line, progress, recorder) {
                        progress.recover_tail(&mut process);
                        return Err(error);
                    }
                }
                Next::Quiet | Next::Closed => break,
            }
        }
    }
    let exit = process.wait().map_err(|source| Error::Spawn {
        binary: launch.binary,
        source,
    })?;

    let halted = match &stopped {
        Some(Stopped::Halted(halt)) => Some(halt.clone()),
        _ => None,
    };
    // A tool can request a pause and the vendor can exit before the next poll.
    let stopped = match stopped {
        None => recorder.pause()?,
        other => other,
    };
    let status = finish(launch.binary, stopped, exit, progress, recorder)?;
    let status = recorder.close(status, exit.code(), progress.billed())?;
    Ok(Finished {
        halted,
        run: recorder.run,
        status,
        session_id: progress.outcome.session_id.take(),
        final_message: progress.outcome.final_message.take(),
        last_error: progress.last_error.take(),
    })
}

/// How a run ended, for a caller that acts on the answer.
pub(in crate::commands) struct Finished {
    pub(in crate::commands) run: i64,
    pub(in crate::commands) status: Status,
    pub(in crate::commands) session_id: Option<String>,
    pub(in crate::commands) final_message: Option<String>,
    /// The message of the last error event, when there was one.
    pub(in crate::commands) last_error: Option<String>,
    /// The halt that stopped the run, when one did.
    pub(in crate::commands) halted: Option<OpenHalt>,
}

/// The flag that an interrupt or terminate signal sets. A process may install
/// its handler once, and one command may make several runs, so the first run
/// installs it and the later ones share the flag.
fn interrupt_flag() -> Result<&'static AtomicBool, Error> {
    static INTERRUPTED: AtomicBool = AtomicBool::new(false);
    static INSTALLED: OnceLock<Result<(), ctrlc::Error>> = OnceLock::new();
    let installed =
        INSTALLED.get_or_init(|| ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::SeqCst)));
    match installed {
        Ok(()) => Ok(&INTERRUPTED),
        Err(_) => Err(Error::SignalHandler),
    }
}

/// Reads the vendor's lines until it closes its output, or until an interrupt
/// or the deadline says to stop it.
fn pump(
    process: &mut VendorProcess,
    progress: &mut Progress,
    recorder: &Recorder<'_>,
    interrupted: &AtomicBool,
    deadline: Option<(u64, Instant)>,
    launch: &Launch<'_>,
) -> Result<Option<Stopped>, Error> {
    recorder.store.note_vendor(recorder.run, process.id())?;
    let mut halt_checked: Option<Instant> = None;
    loop {
        // An ancestor may receive the master pause first. Its group TERM
        // reaches nested recorders before their next scheduled store poll.
        let signalled = interrupted.load(Ordering::SeqCst);
        if signalled || halt_checked.is_none_or(|last| last.elapsed() >= HALT_INTERVAL) {
            if let Some(halt) = recorder.store.open_halt()? {
                return Ok(Some(Stopped::Halted(halt)));
            }
            if let Some(job) = launch.job
                && let Some(reason) = recorder.store.run_stop(
                    job,
                    launch.packet,
                    // Only an agent already at work needs time to report a block.
                    if halt_checked.is_none() {
                        0
                    } else {
                        BLOCK_GRACE_S
                    },
                    Some(recorder.run),
                )?
            {
                return Ok(Some(Stopped::Requested(reason)));
            }
            if let Some(paused) = recorder.pause()? {
                return Ok(Some(paused));
            }
            if signalled {
                return Ok(Some(Stopped::Interrupted));
            }
            if halt_checked.is_none() {
                process
                    .release(launch.stdin.clone())
                    .map_err(|source| Error::Spawn {
                        binary: launch.binary,
                        source,
                    })?;
            }
            halt_checked = Some(Instant::now());
        }
        if let Some((seconds, started)) = deadline
            && started.elapsed() >= Duration::from_secs(seconds)
        {
            return Ok(Some(Stopped::TimedOut(seconds)));
        }
        match process.next(POLL_INTERVAL)? {
            Next::Line(stream, line) => read_line(stream, &line, progress, recorder)?,
            Next::Quiet => {}
            Next::Closed => return Ok(None),
        }
    }
}

fn read_line(
    stream: Stream,
    line: &str,
    progress: &mut Progress,
    recorder: &Recorder<'_>,
) -> Result<(), Error> {
    if stream == Stream::Stderr {
        recorder.keep_raw(stream, line)?;
        if let Some(reason) = Interruption::diagnostic(line) {
            progress.diagnostic_limit = Some(reason);
        }
        if progress.stderr_tail.len() == STDERR_TAIL_LINES {
            progress.stderr_tail.remove(0);
        }
        progress.stderr_tail.push(line.to_owned());
        return Ok(());
    }
    // Some vendors fail before the event stream starts. Only use a
    // plain diagnostic when the process actually fails.
    let Ok(json) = serde_json::from_str::<Value>(line) else {
        recorder.keep_raw(stream, line)?;
        progress.diagnostic_limit = Interruption::diagnostic(line).or(progress.diagnostic_limit);
        return Ok(());
    };
    let child = progress.normaliser.is_child(&json, &progress.outcome);
    if !child && let Some(reason) = Interruption::error_envelope(&json) {
        progress.diagnostic_limit = Some(reason);
    }
    // A failed first write must still leave the session ID for local recovery.
    let events = progress.normaliser.read(&json, &mut progress.outcome);
    recorder.keep_raw(stream, line)?;
    for event in events {
        match &event {
            Event::Text { text } if !child => progress.last_text = Some(text.clone()),
            Event::Error { message } if !child => progress.last_error = Some(message.clone()),
            Event::ToolCall { input, .. } => note_skill_read(progress, recorder, input)?,
            _ => {}
        }
        recorder.emit(&event)?;
    }
    note_turns(progress, recorder)?;
    announce_session(progress, recorder)
}

/// Writes the tally of tokens to the run's row when it has grown, so a view
/// shows what the run spends while it goes.
fn note_turns(progress: &mut Progress, recorder: &Recorder<'_>) -> Result<(), Error> {
    let Some(turns) = &progress.outcome.turns else {
        return Ok(());
    };
    if progress.turns_written.as_ref() == Some(turns) {
        return Ok(());
    }
    recorder.store.note_turns(recorder.run, turns)?;
    progress.turns_written = Some(turns.clone());
    Ok(())
}

fn note_skill_read(
    progress: &mut Progress,
    recorder: &Recorder<'_>,
    input: &Value,
) -> Result<(), Error> {
    let Some(reads) = &mut progress.skill_reads else {
        return Ok(());
    };
    if !reads.note(input) {
        return Ok(());
    }
    recorder.store.note_skills_read(recorder.run, reads.read())
}

/// Stores and prints the session id the first time the vendor tells it, so a
/// run that is killed later can still be resumed.
fn announce_session(progress: &mut Progress, recorder: &Recorder<'_>) -> Result<(), Error> {
    let session = &progress.outcome.session_id;
    let native_count = progress.outcome.native_session_ids.len();
    let changed = progress.announced_session != *session;
    if !changed && progress.native_count == native_count {
        return Ok(());
    }
    recorder
        .store
        .note_session(recorder.run, &progress.outcome)?;
    progress.native_count = native_count;
    let Some(session_id) = session.clone().filter(|_| changed) else {
        return Ok(());
    };
    progress.announced_session = Some(session_id.clone());
    recorder.emit(&Event::Session {
        session_id,
        model: progress.outcome.model.clone(),
    })
}

/// Decides how the run ended, and reports an error for a failure the vendor's
/// stream did not explain.
fn finish(
    binary: &str,
    stopped: Option<Stopped>,
    exit: ExitStatus,
    progress: &mut Progress,
    recorder: &Recorder<'_>,
) -> Result<Status, Error> {
    if progress.outcome.final_message.is_none() {
        progress.outcome.final_message = progress
            .normaliser
            .partial_message()
            .or_else(|| progress.last_text.take());
    }
    if let Some(stop) = &stopped {
        progress.outcome.interruption = stop.interruption();
    } else if progress.outcome.failed || !exit.success() {
        let from_error = progress
            .last_error
            .as_deref()
            .and_then(Interruption::diagnostic);
        progress.outcome.interruption = progress
            .outcome
            .interruption
            .or(from_error)
            .or(progress.diagnostic_limit)
            .or_else(|| exit.code().is_none().then_some(Interruption::Interrupted));
    }
    let (status, message) = match stopped {
        Some(stop) => (Status::Killed, Some(stop.message())),
        None if exit.success() && !progress.outcome.failed => match progress.outcome.interruption {
            Some(Interruption::Network) => (
                Status::Failed,
                Some(format!(
                    "`{binary}` lost its connection. Resume once the network is available"
                )),
            ),
            Some(reason) => (
                Status::Failed,
                Some(format!("`{binary}` was interrupted ({})", reason.as_str())),
            ),
            None => (Status::Completed, None),
        },
        None if progress.last_error.is_some() => (Status::Failed, None),
        None => {
            let ending = match exit.code() {
                Some(code) => format!("`{binary}` exited with status {code}"),
                None => format!("`{binary}` was ended by a signal"),
            };
            let stderr = progress.stderr_tail.join(" | ");
            let message = if stderr.is_empty() {
                ending
            } else {
                format!("{ending}: {stderr}")
            };
            (Status::Failed, Some(message))
        }
    };
    if let Some(message) = message {
        recorder.emit(&Event::Error {
            message: message.clone(),
        })?;
        progress.last_error = Some(message);
    }
    Ok(status)
}
