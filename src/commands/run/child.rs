//! Provides the vendor's child process as a stream of lines, to support live
//! recording so that a run can be read, timed out and stopped from one loop.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::ioctl_fionread;

use crate::error::Error;
use crate::vendors::VendorName;
use crate::vendors::event::Stream;

const WAIT_FOR_RECORDER: &str = "--wait-for-recorder";
const START: [u8; 1] = [1];

/// Handle the recorder's private child before parsing a regular CLI command.
/// A killed recorder closes the pipe. Only the recorded child may start work.
#[doc(hidden)]
pub fn vendor_entry() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != WAIT_FOR_RECORDER || crate::halt::calling_run().is_none() {
        return None;
    }
    let name = args.next()?;
    let binary = VendorName::ALL
        .into_iter()
        .map(|vendor| vendor.vendor().facts().binary)
        .find(|binary| name == *binary)?;
    // Read one byte without buffering any of the prompt for the vendor.
    let mut signal = [0_u8];
    if rustix::io::read(io::stdin(), &mut signal[..]) != Ok(1) || signal != START {
        return Some(ExitCode::FAILURE);
    }
    // exec preserves the PID and process group already saved in the store.
    let source = Command::new(binary).args(args).exec();
    let _ = writeln!(io::stderr(), "failed to start `{binary}`: {source}");
    Some(ExitCode::FAILURE)
}

/// What the child has to say within one wait.
pub(super) enum Next {
    Line(Stream, String),
    Quiet,
    /// The child has exited and no more output is expected.
    Closed,
}

pub(super) struct VendorProcess {
    child: Child,
    exited: bool,
    pipes: Vec<Pipe>,
    lines: VecDeque<(Stream, String)>,
}

struct Pipe {
    file: File,
    stream: Stream,
    partial: Vec<u8>,
}

/// How long a stopped child and the tools it started get to end by
/// themselves before they are killed.
const GRACE: Duration = Duration::from_secs(3);

impl VendorProcess {
    /// Start the group first. The recorder releases it after storing its PID.
    ///
    /// # Errors
    /// The error of the spawn.
    pub(super) fn spawn(
        binary: &str,
        args: &[String],
        cwd: &Path,
        env_remove: &[&str],
        env_set: &[(String, String)],
    ) -> io::Result<VendorProcess> {
        let mut command = Command::new(std::env::current_exe()?);
        command
            .arg(WAIT_FOR_RECORDER)
            .env_remove(super::LEAD_LAUNCH)
            .arg(binary)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own process group, so that stopping the run also stops the
            // tools the vendor started.
            .process_group(0);
        for variable in env_remove {
            command.env_remove(variable);
        }
        // Under a git hook these name the hook's repository: the agent's git
        // must act on the folder it works in.
        for variable in crate::packets::git::REPOSITORY_VARIABLES {
            command.env_remove(variable);
        }
        command.envs(env_set.iter().map(|(name, value)| (name, value)));
        let mut child = command.spawn()?;

        let mut pipes = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            pipes.push(Pipe::new(stdout.into(), Stream::Stdout));
        }
        if let Some(stderr) = child.stderr.take() {
            pipes.push(Pipe::new(stderr.into(), Stream::Stderr));
        }
        Ok(VendorProcess {
            child,
            exited: false,
            pipes,
            lines: VecDeque::new(),
        })
    }

    pub(super) fn release(&mut self, prompt: Option<String>) -> io::Result<()> {
        let mut pipe = self
            .child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("the vendor was already released"))?;
        pipe.write_all(&START)?;
        if let Some(prompt) = prompt {
            // A long prompt must not prevent the recorder reading early output.
            thread::spawn(move || pipe.write_all(prompt.as_bytes()).is_ok());
        }
        Ok(())
    }

    pub(super) fn id(&self) -> u32 {
        self.child.id()
    }

    fn exited(&mut self) -> io::Result<bool> {
        self.exited = self.exited || crate::process::exited(&self.child)?;
        Ok(self.exited)
    }

    pub(super) fn next(&mut self, wait: Duration) -> Result<Next, Error> {
        let mut ended = false;
        if self.lines.is_empty() {
            ended = self
                .read_ready(wait)
                .map_err(|source| Error::VendorOutput { source })?;
        }
        Ok(match self.lines.pop_front() {
            Some((stream, line)) => Next::Line(stream, line),
            None if ended => Next::Closed,
            None => Next::Quiet,
        })
    }

    /// Once the vendor exits, take exactly the bytes waiting in each pipe.
    /// A slow recorder can still consume the entire backlog. An inherited
    /// writer cannot hold the run open or keep adding lines indefinitely.
    fn read_ready(&mut self, wait: Duration) -> io::Result<bool> {
        if self.exited()? {
            for mut pipe in self.pipes.drain(..) {
                pipe.read_available(&mut self.lines, true)?;
            }
            return Ok(true);
        }
        if self.pipes.is_empty() {
            // The child can close its pipes and keep running. The caller
            // must still poll the deadline and the halt flag.
            thread::sleep(wait);
            return Ok(false);
        }
        let timeout = Timespec::try_from(wait).map_err(io::Error::other)?;
        let mut fds: Vec<_> = self
            .pipes
            .iter()
            .map(|pipe| PollFd::new(&pipe.file, PollFlags::IN))
            .collect();
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => return Ok(false),
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        let ready: Vec<_> = fds.iter().map(|fd| !fd.revents().is_empty()).collect();
        for (index, active) in ready.into_iter().enumerate().rev() {
            if active && self.pipes[index].read_available(&mut self.lines, false)? {
                self.pipes.remove(index);
            }
        }
        Ok(false)
    }

    /// Drain the owned group even on a normal exit. Keep the vendor waitable
    /// through the last signal, then only observe whether its group has gone.
    pub(super) fn stop(&mut self) -> Result<(), Error> {
        let pid = i64::from(self.id());
        let failed = |source| Error::StopProcess { pid, source };
        // The error path can reach here before the first output poll. If
        // the OS no longer recognises our child, never signal a stale ID.
        self.exited().map_err(failed)?;
        crate::process::request_stop(&self.child).map_err(failed)?;
        let deadline = Instant::now() + GRACE;
        let poll = Duration::from_millis(50);
        while Instant::now() < deadline {
            let ended = self.exited().map_err(failed)?;
            if ended && !crate::process::tools_left(&self.child) {
                break;
            }
            // Leave room in the pipe for the vendor's final report without
            // buffering unlimited output from a child that ignores TERM.
            if !ended && self.room_for_report() && self.read_ready(poll).is_ok() {
                continue;
            }
            thread::sleep(poll);
        }
        crate::process::kill_group(&self.child).map_err(failed)?;
        // A successful signal does not mean every writer has exited. Keep
        // the running row for recovery if the group cannot be drained.
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            if self.child.try_wait().map_err(failed)?.is_some()
                && !crate::process::group_alive(&self.child)
            {
                self.exited = true;
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(failed(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the vendor group is still present after SIGKILL",
                )));
            }
            thread::sleep(poll);
        }
    }

    fn room_for_report(&self) -> bool {
        const MAX_DRAIN: usize = 4 * 1024 * 1024;
        let pending: usize = self.pipes.iter().map(|p| p.partial.len()).sum();
        let queued: usize = self.lines.iter().map(|(_, line)| line.len() + 1).sum();
        pending + queued < MAX_DRAIN
    }

    /// # Errors
    /// The error of waiting for the child.
    pub(super) fn wait(mut self) -> io::Result<ExitStatus> {
        self.child.wait()
    }
}

impl Pipe {
    fn new(fd: OwnedFd, stream: Stream) -> Self {
        Self {
            file: fd.into(),
            stream,
            partial: Vec::new(),
        }
    }

    /// This process owns the only reader. After poll reports data or a
    /// hangup, zero queued bytes means EOF. A final line needs no newline.
    fn read_available(
        &mut self,
        lines: &mut VecDeque<(Stream, String)>,
        ended: bool,
    ) -> io::Result<bool> {
        let available = ioctl_fionread(&self.file)?;
        let mut bytes = Vec::new();
        (&self.file).take(available).read_to_end(&mut bytes)?;
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            self.partial.extend_from_slice(part);
            if part.ends_with(b"\n") {
                self.emit(lines);
            }
        }
        let closed = ended || available == 0;
        if closed && !self.partial.is_empty() {
            self.emit(lines);
        }
        Ok(closed)
    }

    fn emit(&mut self, lines: &mut VecDeque<(Stream, String)>) {
        let line = String::from_utf8_lossy(&self.partial);
        lines.push_back((self.stream, line.trim_end_matches(['\n', '\r']).to_owned()));
        self.partial.clear();
    }
}

/// This very binary, and a PATH that has its folder first: an agent and the
/// agents it starts call `super-code` by name, installed or not.
///
/// # Errors
/// [`Error::Io`] when the binary or the PATH cannot be known.
pub(in crate::commands) fn this_binary() -> Result<(PathBuf, std::ffi::OsString), Error> {
    let binary = std::env::current_exe().map_err(|source| Error::Io {
        path: PathBuf::from("super-code"),
        source,
    })?;
    let mut path: Vec<PathBuf> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    if let Some(folder) = binary.parent() {
        path.insert(0, folder.to_path_buf());
    }
    let path = std::env::join_paths(path).map_err(|error| Error::Io {
        path: binary.clone(),
        source: std::io::Error::other(error),
    })?;
    Ok((binary, path))
}
