//! Provides the vendor's child process as a stream of lines, to support live
//! recording so that a run can be read, timed out and stopped from one loop.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::vendors::event::Stream;

/// What the child has to say within one wait.
pub(super) enum Next {
    Line(Stream, String),
    Quiet,
    /// The child closed stdout and stderr: it is over.
    Closed,
}

pub(super) struct VendorProcess {
    child: Child,
    lines: Receiver<(Stream, String)>,
}

/// How long a stopped child gets to end by itself before it is killed.
const GRACE: Duration = Duration::from_secs(3);

impl VendorProcess {
    /// Starts `binary` in `cwd`. `stdin` is written to the child and closed;
    /// with `None` the child reads an empty stdin.
    ///
    /// # Errors
    /// The error of the spawn.
    pub(super) fn spawn(
        binary: &str,
        args: &[String],
        cwd: &Path,
        stdin: Option<String>,
        env_remove: &[&str],
        env_set: &[(String, String)],
    ) -> io::Result<VendorProcess> {
        let mut command = Command::new(binary);
        command
            .args(args)
            .current_dir(cwd)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own process group, so that stopping the run also stops the
            // tools the vendor started.
            .process_group(0);
        for variable in env_remove {
            command.env_remove(variable);
        }
        command.envs(env_set.iter().map(|(name, value)| (name, value)));
        let mut child = command.spawn()?;

        let (sender, lines) = mpsc::channel();
        if let Some(stdout) = child.stdout.take() {
            send_lines(stdout, Stream::Stdout, sender.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            send_lines(stderr, Stream::Stderr, sender);
        }
        if let (Some(mut pipe), Some(prompt)) = (child.stdin.take(), stdin) {
            // On its own thread: a long prompt must not block the reading of
            // what the child already writes. A child that ends before it read
            // all of it closes the pipe, and its exit status tells the rest.
            thread::spawn(move || pipe.write_all(prompt.as_bytes()).is_ok());
        }
        Ok(VendorProcess { child, lines })
    }

    pub(super) fn next(&self, wait: Duration) -> Next {
        match self.lines.recv_timeout(wait) {
            Ok((stream, line)) => Next::Line(stream, line),
            Err(RecvTimeoutError::Timeout) => Next::Quiet,
            Err(RecvTimeoutError::Disconnected) => Next::Closed,
        }
    }

    /// Asks the child's whole process group to end, and kills it if it has
    /// not ended after a grace period.
    pub(super) fn stop(&mut self) {
        self.signal_group("TERM");
        let deadline = Instant::now() + GRACE;
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        self.signal_group("KILL");
    }

    /// A signal that cannot be sent means the group is already gone, which is
    /// what stopping wants, so the result of `kill` is not looked at.
    fn signal_group(&self, signal: &str) {
        let group = format!("-{}", self.child.id());
        let sent = Command::new("kill")
            .args(["-s", signal, "--", &group])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        drop(sent);
    }

    /// # Errors
    /// The error of waiting for the child.
    pub(super) fn wait(mut self) -> io::Result<ExitStatus> {
        self.child.wait()
    }
}

/// Sends each line of `pipe` until it closes. Bytes that are not UTF-8 are
/// replaced, so one bad byte never ends the reading.
fn send_lines<R: Read + Send + 'static>(pipe: R, stream: Stream, sender: Sender<(Stream, String)>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            match reader.read_until(b'\n', &mut bytes) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let line = String::from_utf8_lossy(&bytes);
            let line = line.trim_end_matches(['\n', '\r']).to_owned();
            // The receiver is gone once the run was stopped; nobody reads on.
            if sender.send((stream, line)).is_err() {
                return;
            }
        }
    });
}
