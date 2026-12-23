//! Provides process and group signals, to support safe recovery so that
//! an unavailable shell utility cannot release a live writer's checkout.

use std::io;
use std::process::Child;

use rustix::io::Errno;
use rustix::process::{self, Pid, Signal};

fn positive(id: i64) -> Option<Pid> {
    i32::try_from(id)
        .ok()
        .filter(|id| *id > 0)
        .and_then(Pid::from_raw)
}

/// A process may be visible but inaccessible. Only a missing process
/// allows recovery to take over its work.
pub(crate) fn alive(id: i64) -> bool {
    positive(id).is_some_and(|pid| process::test_kill_process(pid) != Err(Errno::SRCH))
}

pub(crate) fn group_alive(child: &Child) -> bool {
    process::test_kill_process_group(Pid::from_child(child)) != Err(Errno::SRCH)
}

/// A process that exits between the check and the signal is already stopped.
fn signalled(result: Result<(), Errno>) -> io::Result<()> {
    match result {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn terminate(id: i64) -> io::Result<()> {
    let pid = positive(id).ok_or_else(|| io::Error::other("invalid recorder process ID"))?;
    signalled(process::kill_process(pid, Signal::TERM))
}

pub(crate) fn request_stop(child: &Child) -> io::Result<()> {
    signalled(process::kill_process_group(
        Pid::from_child(child),
        Signal::TERM,
    ))
}

pub(crate) fn kill_group(child: &Child) -> io::Result<()> {
    signalled(process::kill_process_group(
        Pid::from_child(child),
        Signal::KILL,
    ))
}
