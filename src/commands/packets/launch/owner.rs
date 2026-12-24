//! Provides detached owner launches, to support packet recovery so that an
//! interrupted owner keeps its worktree, original brief and earlier sessions.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{JobPlace, Launch};
use crate::commands::run::{Detached, ORCHESTRATION, handoff, this_binary};
use crate::error::Error;
use crate::packets::{BRIEF_FILE, FITTED_FILE, VALIDATION_FILE};
use crate::store::{PacketRecord, Store};

/// The prompt each orchestrator is started with, kept in its packet.
const PROMPT_FILE: &str = "prompt.md";
/// What an orchestrator started in the worktree of an earlier one is told.
const EARLIER: &str = "\n\nAn earlier orchestrator of this job ended before `super-code check done` \
     accepted its work. Its work so far is in your worktree: read it (`git status`, `git diff`) \
     and carry on from it.";
const PAUSED: &str = "\n\nContinue the same packet after an interruption. Inspect `git status`, \
     `git diff` and `super-code check list` before acting. Keep the recorded pattern and round. \
     Resume an interrupted worker from its latest run with `super-code run --resume <RUN> --summary`. Give new text only to change the instructions. \
     Add `--fresh` only when the saved session cannot continue. Preserve completed workers' results.";

/// The fixed text every orchestrator gets after its fitted job: the limits
/// super-code holds, then the policy, which says how to orchestrate. The
/// orchestrator writes none of the work, so the judge is never its author.
fn fixed_text(packet: &PacketRecord, brief: &Path, tree: &Path, policy: &str) -> String {
    let earlier = match packet.run_id {
        None => "",
        Some(_) if packet.status == "paused" => PAUSED,
        Some(_) => EARLIER,
    };
    format!(
        "\
## How this job runs

You are the orchestrator of this job. Agents do the work. You start them, read their work, and judge it against the validation file. You do not write the work yourself; a small fix also goes to a worker, by resuming its run.{earlier}

Files:
- Validation: {packet}/{VALIDATION_FILE}. Never edit it. Run `super-code check list` for the effective commands.
- The whole request, for context only: {brief}.
- Your worktree: {tree}. All work happens in it.

Rules:
- [ ] Start every agent with `super-code run`, as the policy below says. Do not use the sub-agent tool of your own harness.
- [ ] If no pattern is recorded, run `super-code check pattern <pattern> --step <n> --reason \"<why>\"` once before the first agent. Use the number of the step of `## Choose` that settled it.

Loop:
1. Read `super-code sessions {job} --include-lead` and `super-code show <RUN>` for prior results. Start or resume only outstanding work.
2. When they end, run `super-code check run`. Super-code runs every check that has a command.
3. For each check without a command, read the work. IF it passes, THEN run `super-code check pass <ID> --evidence \"<path:line, or command and output>\"`.
4. IF a must fails, THEN distinguish a work defect from a command defect. Send work defects back to the worker. For a proven command defect use the independent review below. Go to step 2.
5. IF a negotiable cannot pass, THEN run `super-code check fail <ID> --reason \"<why>\"`. Continue.
6. Wait for workers to exit. Inspect and merge the selected writer trees. Run `super-code check done`. IF it lists open checks, THEN go to step 2.
Do this loop UNTIL `super-code check done` accepts the job, OR a must is blocked.

Validation recovery:
- IF validation is missing or edited, THEN run `super-code check restore` and retry. For check-cannot-run, fix the environment or checkout and retry.
- IF a recorded command failure proves a faulty check in automatically confirmed work, THEN use `super-code check repair <ID> --run <command> --reason <why> --evidence <path:line and observation or backticked command and output>`. Keep the requirement intact. The CLI asks a fresh reviewer. Only after approval, rerun the check and report the review number. A declined review cannot waive a must.
- IF the review is interrupted, THEN report the interruption and preserve evidence. Once the cause is resolved, rerun the check and request a fresh review for a confirmed defect. Never resume a reviewer as a worker.

Stops:
- IF a required dependency prevents you from continuing, THEN report pending work and preserve edits first. Run `super-code pause database` for a database outage or use `access`, `network`, `capacity` or `unavailable` for the matching cause. This ends your turn.
- IF a worker pauses or a provider limit interrupts work, THEN inspect `super-code downtime {job}`, keep every checkout and report the run ID, paths and remaining check. Stop without retrying or blocking a must.
- IF you know that a must cannot pass, THEN run `super-code check block <ID> --reason \"<why>\"`, and stop. The loop.on_block setting determines whether other packets stop too.
- IF super-code says that a must is blocked, THEN stop.
- IF super-code prints a line that starts with `super-code HALT:`, THEN stop at once, and end with that line.

Each `check` command prints a meter: the time, runs, tokens and cost of this job so far.

When `super-code check done` accepts the job, end with the report the policy asks for, what changed, and the reason for each negotiable that was not met.

# The policy

{policy}",
        packet = packet.dir,
        job = packet.job,
        brief = brief.display(),
        tree = tree.display(),
        policy = policy.trim_end(),
    )
}

/// Starts one orchestrator as a detached `super-code run`, and returns its
/// run id once it has recorded itself.
pub(super) fn start_one(
    place: &JobPlace,
    store: &Store,
    packet: &PacketRecord,
    tree: &Path,
    launch: &Launch<'_>,
    base: &str,
) -> Result<i64, Error> {
    let dir = PathBuf::from(&packet.dir);
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| Error::Io { path, source }
    };
    let fitted = fs::read_to_string(dir.join(FITTED_FILE)).map_err(io(&dir.join(FITTED_FILE)))?;
    let brief = place.dir.join(BRIEF_FILE);
    let mut prompt = format!(
        "{}\n\n{}",
        fitted.trim_end(),
        fixed_text(packet, &brief, tree, launch.policy)
    );
    if packet.run_id.is_some() {
        prompt.push_str(&handoff(store, packet)?);
    }
    let prompt_path = dir.join(PROMPT_FILE);
    fs::write(&prompt_path, prompt).map_err(io(&prompt_path))?;

    let (binary, path) = this_binary()?;
    let mut command = Command::new(&binary);
    command
        .arg("run")
        .arg(format!("--packet-owner={}", packet.run_id.unwrap_or(0)));
    if let Some(previous) = packet.run_id {
        command.arg("--resume").arg(previous.to_string());
        if launch.fresh || packet.status != "paused" {
            command.arg("--fresh");
        }
    } else {
        command.args(["--purpose", ORCHESTRATION, "--config", launch.config]);
    }
    command
        // As one argument: a label that starts with a dash is still a label.
        .arg(format!("--label={}", packet.label))
        .arg("--cwd")
        .arg(tree)
        .arg("--prompt-file")
        .arg(&prompt_path)
        .args(["--fit-prompt", "append"])
        .current_dir(tree)
        .env("SUPER_CODE_JOB", &packet.job)
        .env("SUPER_CODE_PACKET", &packet.dir)
        .envs(store.child_environment())
        .env("SUPER_CODE_BASE", base)
        .env("PATH", path);
    Detached {
        job: &place.job,
        folder: &dir,
        agent: format!("the orchestrator of {}", packet.id),
    }
    .start(store, &mut command, None, |_| {
        Ok(store
            .packet_by_dir(&packet.dir)?
            .and_then(|now| now.run_id)
            .filter(|run| Some(*run) != packet.run_id))
    })
}
