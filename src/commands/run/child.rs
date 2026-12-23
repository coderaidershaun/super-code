//! Provides the vendor's child process as a stream of lines, to support live
//! recording so that a run can be read, timed out and stopped from one loop.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::ioctl_fionread;

use crate::error::Error;
use crate::vendors::event::Stream;

/// What the child has to say within one wait.
pub(super) enum Next {
    Line(Stream, String),
    Quiet,
    /// The child has exited and no more output is expected.
    Closed,
}

pub(super) struct VendorProcess {
    child: Child,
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
        if let (Some(mut pipe), Some(prompt)) = (child.stdin.take(), stdin) {
            // On its own thread: a long prompt must not block the reading of
            // what the child already writes. A child that ends before it read
            // all of it closes the pipe, and its exit status tells the rest.
            thread::spawn(move || pipe.write_all(prompt.as_bytes()).is_ok());
        }
        Ok(VendorProcess {
            child,
            pipes,
            lines: VecDeque::new(),
        })
    }

    pub(super) fn id(&self) -> u32 {
        self.child.id()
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
        if self.child.try_wait()?.is_some() {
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

    /// Asks the child's whole process group to end, and kills what is left of
    /// it after a grace period: the child, or a tool it started that ignores
    /// the request though the child itself has ended.
    pub(super) fn stop(&mut self) -> Result<(), Error> {
        let pid = i64::from(self.id());
        let failed = |source| Error::StopProcess { pid, source };
        crate::process::request_stop(&self.child).map_err(failed)?;
        let deadline = Instant::now() + GRACE;
        let poll = Duration::from_millis(50);
        while Instant::now() < deadline {
            let ended = self.child.try_wait().map_err(failed)?.is_some();
            if ended && !crate::process::group_alive(&self.child) {
                return Ok(());
            }
            // Leave room in the pipe for the vendor's final report without
            // buffering unlimited output from a child that ignores TERM.
            if !ended && self.room_for_report() && self.read_ready(poll).is_ok() {
                continue;
            }
            thread::sleep(poll);
        }
        crate::process::kill_group(&self.child).map_err(failed)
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
