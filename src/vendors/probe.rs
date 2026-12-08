//! Provides lookups of a vendor's installed CLI, to support discovery so that an
//! agent learns what is installed, and its models, without a hanging child.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// The full path of `binary` on `PATH`, when it is there.
#[must_use]
pub fn find_on_path(binary: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|folder| folder.join(binary))
        .find(|candidate| candidate.is_file())
}

/// What `binary` prints on stdout for `args`, or `None` when it is missing,
/// fails or takes longer than `limit`. A CLI that is not signed in may wait
/// for a login, so the child is killed at the limit.
#[must_use]
pub fn output_within(binary: &str, args: &[&str], limit: Duration) -> Option<String> {
    let mut child = Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut text = String::new();
        stdout.read_to_string(&mut text).map(|_| text)
    });

    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = reader.join().ok()?.ok()?;
                return status.success().then_some(text);
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                // The child ran out of time or cannot be waited for; without
                // a kill the reader thread would never see the pipe close.
                child.kill().ok()?;
                child.wait().ok()?;
                return None;
            }
        }
    }
}

/// The first version-like word (digits with a dot) of `--version` output.
#[must_use]
pub fn version_in(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_ascii_alphanumeric()))
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'))
        .map(str::to_owned)
}
