//! Provides the running of one command check by super-code itself, to support
//! validation that no agent can report on its own so that an exit status, not an
//! agent's word, decides a command check.

use std::fs::{self, File};
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::validation::{Check, DEFAULT_TIMEOUT_S, Expect};

/// The most output kept with a result.
pub const KEPT_BYTES: usize = 4000;

/// How one command check went.
#[derive(Debug, Clone)]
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
    let command = check.run.as_deref().unwrap_or_default();
    let timeout = Duration::from_secs(check.timeout_s.unwrap_or(DEFAULT_TIMEOUT_S));
    let output_path = super::scratch_path("check");
    let output = File::create(&output_path)?;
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
        .stderr(output)
        .process_group(0)
        .spawn()?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if started.elapsed() >= timeout {
            kill_group(child.id());
            child.wait()?;
            break None;
        }
        thread::sleep(Duration::from_millis(20));
    };
    let bytes = fs::read(&output_path).unwrap_or_default();
    // A file left in the system's temporary folder harms nothing.
    let _ = fs::remove_file(&output_path);
    let text = String::from_utf8_lossy(&bytes);
    let kept = tail(&text, KEPT_BYTES);
    let Some(status) = status else {
        return Ok(Outcome {
            passed: false,
            fault: Some(format!("timed out after {} s", timeout.as_secs())),
            exit: None,
            output: kept,
        });
    };
    let exit = status.code();
    let fault = judge(check.expect.as_ref(), exit, &text);
    Ok(Outcome {
        passed: fault.is_none(),
        fault,
        exit,
        output: kept,
    })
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

fn kill_group(pid: u32) {
    // A group that is gone already is what stopping wants.
    let sent = Command::new("kill")
        .args(["-s", "KILL", "--", &format!("-{pid}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    drop(sent);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn check(run: &str, expect: Option<Expect>, timeout_s: Option<u64>) -> Check {
        Check {
            id: "M1".to_owned(),
            check: "It holds.".to_owned(),
            run: Some(run.to_owned()),
            expect,
            timeout_s,
            observe: None,
            waive_only_if: None,
        }
    }

    fn outcome(check: &Check) -> Outcome {
        let tree = tempfile::tempdir().expect("tempdir");
        let env = [("PICKED".to_owned(), "yes".to_owned())];
        let place = Place {
            tree: tree.path(),
            env: &env,
        };
        run_check(check, &place).expect("sh runs")
    }

    #[test]
    fn the_exit_status_and_the_output_decide() {
        assert!(outcome(&check("echo $PICKED", None, None)).passed);
        let failed = outcome(&check("echo oops >&2; exit 101", None, None));
        assert_eq!(failed.fault.as_deref(), Some("exit 101 (expected 0)"));
        assert!(failed.output.contains("oops"));
        let has = Expect {
            exit: Some(1),
            output_has: vec!["ready".to_owned()],
            output_lacks: vec!["panic".to_owned()],
        };
        assert!(outcome(&check("echo ready; exit 1", Some(has.clone()), None)).passed);
        let lacking = outcome(&check("echo panic ready; exit 1", Some(has), None));
        assert_eq!(lacking.fault.as_deref(), Some("the output has `panic`"));
    }

    #[test]
    fn a_command_that_runs_too_long_fails() {
        let slow = outcome(&check("sleep 5", None, Some(1)));
        assert_eq!(slow.fault.as_deref(), Some("timed out after 1 s"));
    }

    #[test]
    fn the_tail_keeps_the_end() {
        assert_eq!(tail("abcdef", 3), "def");
        assert_eq!(tail("ab", 3), "ab");
    }
}
