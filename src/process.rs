//! Provides process and group signals, to support safe recovery so that
//! an unavailable shell utility cannot release a live writer's checkout.

use std::io;
use std::process::Child;

use rustix::io::Errno;
use rustix::process::{self, Pid, Signal, WaitId, WaitIdOptions};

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

/// A nested job recorder has its own stop channel. It must survive its
/// parent's vendor exiting so it can stop and collect its own tools.
pub(crate) fn separate_recorder() -> io::Result<()> {
    if process::getpgrp() != process::getpid() {
        process::setpgid(None, None)?;
    }
    Ok(())
}

/// Observe the exit without reaping. Keeping our child waitable reserves
/// its PID until we have finished signalling its process group.
pub(crate) fn exited(child: &Child) -> io::Result<bool> {
    let id = Pid::from_child(child);
    let flags = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    Ok(rustix::io::retry_on_intr(|| process::waitid(WaitId::Pid(id), flags))?.is_some())
}

/// Decide whether to allow more grace after the leader exits. The final
/// group signal and the post-reap liveness check do not rely on this hint.
pub(crate) fn tools_left(child: &Child) -> bool {
    let group = Pid::from_child(child);
    // Linux counts the waitable leader itself in a group signal probe.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Ok(entries) = std::fs::read_dir("/proc") {
        return entries.flatten().any(|entry| {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse().ok())
                .and_then(positive)
            else {
                return false;
            };
            pid != group && process::getpgid(Some(pid)) == Ok(group)
        });
    }
    process::test_kill_process_group(group).is_ok()
}

/// A tool may keep writing after its group leader and recorder both exit.
/// Stored IDs are used only to test liveness.
pub(crate) fn vendor_alive(id: i64) -> bool {
    alive(id)
        || positive(id).is_some_and(|pid| process::test_kill_process_group(pid) != Err(Errno::SRCH))
}

/// Darwin can return EPERM when only the waitable leader remains. After
/// reaping we still require the whole vendor group to disappear.
fn signal_group(child: &Child, signal: Signal) -> io::Result<()> {
    match process::kill_process_group(Pid::from_child(child), signal) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        #[cfg(target_vendor = "apple")]
        Err(Errno::PERM) => {
            // Darwin can reject the signal just before waitid reports the
            // exit. Keep the PID reserved and require evidence of the exit.
            let start = std::time::Instant::now();
            while !exited(child)? {
                if start.elapsed() >= std::time::Duration::from_millis(100) {
                    return Err(Errno::PERM.into());
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn request_stop(child: &Child) -> io::Result<()> {
    signal_group(child, Signal::TERM)
}

pub(crate) fn kill_group(child: &Child) -> io::Result<()> {
    signal_group(child, Signal::KILL)
}

#[cfg(target_os = "macos")]
pub(crate) fn boot_id() -> Option<String> {
    let output = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.bootsessionuuid"])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).ok())?
}

#[cfg(target_os = "linux")]
pub(crate) fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn boot_id() -> Option<String> {
    None
}
