//! Provides execution of validation commands, to support independent checks so that the CLI
//! judges the exit status and output itself.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::validation::{Check, DEFAULT_TIMEOUT_S, Expect};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// The most output kept with a result.
pub const KEPT_BYTES: usize = 4000;

/// How one command check went.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct Outcome {
    pub passed: bool,
    /// Why it failed, in a few words, such as `exit 101 (expected 0)`.
    pub fault: Option<String>,
    pub exit: Option<i32>,
    /// The end of what the command printed, stdout and stderr together.
    pub output: String,
}

impl Outcome {
    /// The evidence kept in the store.
    #[must_use]
    pub fn evidence(&self) -> String {
        let head = match (&self.fault, self.exit) {
            (Some(fault), _) => fault.clone(),
            (None, Some(code)) => format!("exit {code}"),
            (None, None) => "ended".to_owned(),
        };
        format!("{head}\n{}", self.output)
    }
}

/// Where and with what a command check runs.
pub struct Place<'a> {
    pub tree: &'a Path,
    /// Variables for the command, such as `SUPER_CODE_BASE`.
    pub env: &'a [(String, String)],
}

/// Runs the command of `check` with `sh -c` in its own process group, and
/// judges it by `expect`.
///
/// # Errors
/// The error of starting `sh` or of its output file: a fault of the workflow,
/// not of the work.
pub fn run_check(check: &Check, place: &Place<'_>) -> io::Result<Outcome> {
    execute(check, place, false)
}

const ENTRY: &str = "--guard-validation";

/// The caller and guard share one directory lock. A signal can kill the
/// caller at any point, including just after spawn. EOF then stops the
/// check while the guard still owns that lock. No fd reaches the shell.
pub(crate) fn run_locked(check: &Check, place: &Place<'_>, lock: &File) -> io::Result<Outcome> {
    let mut request = serde_json::to_vec(check)?;
    request.push(b'\n');
    let mut child = Command::new(std::env::current_exe()?)
        .arg(ENTRY)
        .current_dir(place.tree)
        .envs(place.env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Reserve fd 2 for the directory lock. The shell's stderr goes
        // to the same scratch file as its stdout, as for any validation.
        .stderr(lock.try_clone()?)
        .process_group(0)
        .spawn()?;
    let mut life = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("no validation pipe"))?;
    if let Err(error) = life.write_all(&request) {
        drop(life);
        let _ = child.wait();
        return Err(error);
    }
    let reply = child.wait_with_output()?;
    drop(life);
    if !reply.status.success() {
        return Err(io::Error::other(format!(
            "validation guard ended with {}",
            reply.status
        )));
    }
    let result: Result<Outcome, String> = serde_json::from_slice(&reply.stdout)?;
    result.map_err(io::Error::other)
}

/// Private entry point of the CLI. A missing guard lock or an incomplete
/// request must never start a shell.
#[doc(hidden)]
pub fn validation_entry() -> Option<ExitCode> {
    if std::env::args_os().nth(1)? != ENTRY {
        return None;
    }
    let result = guarded_check().map_err(|error| error.to_string());
    Some(
        if serde_json::to_writer(io::stdout().lock(), &result).is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        },
    )
}

fn guarded_check() -> io::Result<Outcome> {
    let lock = File::from(io::stderr().as_fd().try_clone_to_owned()?);
    if !lock.metadata()?.is_dir() {
        return Err(io::Error::other("missing validation lock"));
    }
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err(io::Error::other("incomplete validation request"));
    }
    let check = serde_json::from_str(&line)?;
    // If PID 1 does not reap orphaned tools, adopt and reap them here.
    #[cfg(target_os = "linux")]
    rustix::process::set_child_subreaper(Some(rustix::process::Pid::INIT))?;
    wait_for_parent(Duration::ZERO)?;
    execute(
        &check,
        &Place {
            tree: Path::new("."),
            env: &[],
        },
        true,
    )
}

/// Any activity after the complete request means the caller went away.
/// A pipe closes even on SIGKILL and cannot be mistaken for a reused PID.
fn wait_for_parent(wait: Duration) -> io::Result<()> {
    let input = io::stdin();
    let mut fds = [PollFd::new(&input, PollFlags::IN)];
    let timeout = Timespec::try_from(wait).map_err(io::Error::other)?;
    match poll(&mut fds, Some(&timeout)) {
        Ok(0) | Err(rustix::io::Errno::INTR) => Ok(()),
        Ok(_) => Err(io::Error::other("validation caller ended")),
        Err(error) => Err(error.into()),
    }
}

/// After waiting for the leader, only observe the group. Release the
/// lock when every writer is gone, even if a filesystem call stalls.
fn drain(child: &Child, _guarded: bool) {
    while crate::process::group_alive(child) {
        #[cfg(target_os = "linux")]
        if _guarded {
            use rustix::process::{Pid, WaitOptions, waitpgid};
            if let Ok(Some(_)) = waitpgid(Pid::from_child(child), WaitOptions::NOHANG) {
                continue;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn execute(check: &Check, place: &Place<'_>, guarded: bool) -> io::Result<Outcome> {
    let command = check.run.as_deref().unwrap_or_default();
    let timeout = Duration::from_secs(check.timeout_s.unwrap_or(DEFAULT_TIMEOUT_S));
    let output_path = super::scratch_path("check");
    let mut output = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&output_path)?;
    // No named scratch file should outlive a killed command.
    fs::remove_file(&output_path)?;
    let mut shell = Command::new("sh");
    // Under a git hook these name the hook's repository: a check that calls
    // git must judge the tree it runs in.
    for variable in super::git::REPOSITORY_VARIABLES {
        shell.env_remove(variable);
    }
    let mut child = shell
        .args(["-c", command])
        .current_dir(place.tree)
        .envs(place.env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output.try_clone()?)
        .process_group(0)
        .spawn()?;
    // Keep the shell waitable until the final signal. Even on success it
    // may have left a writer in its group. Drain on polling errors too.
    let finished = wait_for_shell(&child, timeout, guarded);
    let signal = crate::process::kill_group(&child);
    let status = child.wait()?;
    drain(&child, guarded);
    signal?;
    let finished = finished?;
    output.rewind()?;
    let mut bytes = Vec::new();
    output.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let kept = tail(&text, KEPT_BYTES);
    if !finished {
        return Ok(Outcome {
            passed: false,
            fault: Some(format!("timed out after {} s", timeout.as_secs())),
            exit: None,
            output: kept,
        });
    }
    let exit = status.code();
    let fault = judge(check.expect.as_ref(), exit, &text);
    Ok(Outcome {
        passed: fault.is_none(),
        fault,
        exit,
        output: kept,
    })
}

fn wait_for_shell(child: &Child, timeout: Duration, guarded: bool) -> io::Result<bool> {
    let started = Instant::now();
    loop {
        if crate::process::exited(child)? {
            return Ok(true);
        }
        let wait = timeout
            .saturating_sub(started.elapsed())
            .min(Duration::from_millis(20));
        if wait.is_zero() {
            return Ok(false);
        }
        if guarded {
            wait_for_parent(wait)?;
        } else {
            thread::sleep(wait);
        }
    }
}

fn judge(expect: Option<&Expect>, exit: Option<i32>, output: &str) -> Option<String> {
    let default = Expect::default();
    let expect = expect.unwrap_or(&default);
    let wanted = expect.exit.unwrap_or(0);
    if exit != Some(wanted) {
        let got = exit.map_or_else(|| "a signal".to_owned(), |code| format!("exit {code}"));
        return Some(format!("{got} (expected {wanted})"));
    }
    if let Some(missing) = expect
        .output_has
        .iter()
        .find(|text| !output.contains(*text))
    {
        return Some(format!("the output lacks `{missing}`"));
    }
    if let Some(found) = expect
        .output_lacks
        .iter()
        .find(|text| output.contains(*text))
    {
        return Some(format!("the output has `{found}`"));
    }
    None
}

/// The last `limit` bytes of `text`, cut at a character boundary.
#[must_use]
pub fn tail(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut start = text.len() - limit;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}
