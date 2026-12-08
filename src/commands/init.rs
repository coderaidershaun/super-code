//! Provides `super-code init`, one command that makes a project ready, to support a
//! person's first use so that they need not know which files `/super-code` relies on.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use super::stdout::print_line_to_stdout;
use super::{config, install};
use crate::config::{Configs, DEFAULT_NAME, orchestration, prompt};
use crate::error::Error;

/// Make this project ready: write the configs and the `/super-code` command, then check them.
#[derive(clap::Args)]
#[command(after_help = "\
Does what these three commands do, in this order:
  super-code config init   the default config, the prompt notes and the orchestration table,
                           in .super-code/; a file that is there is left as it is
  super-code install       the /super-code command for each vendor's interactive session
  super-code config check  every config: its keys, purposes, vendors, efforts and skill names

It is safe to run again. stdout: one line for each file, wrote, unchanged or replaced, then
one line for each config checked. The models in the default config are examples: edit
.super-code/config-default.yaml to choose your own.")]
pub struct InitOptions {
    #[command(flatten)]
    install: install::InstallOptions,
}

/// Every step runs even when an earlier one failed, so that one run shows
/// everything that needs attention.
///
/// # Errors
/// The first of: [`Error::Config`] when a file cannot be written, the errors
/// of `install`, and [`Error::ConfigsInvalid`] from the check.
pub fn run(cwd: &Path, options: &InitOptions) -> Result<(), Error> {
    let configs = Configs::of(cwd);
    let written = [
        (configs.write_default()?, configs.path(DEFAULT_NAME)),
        (prompt::write_default(cwd)?, prompt::path(cwd)),
        (orchestration::write_default(cwd)?, orchestration::path(cwd)),
    ];
    for (wrote, path) in written {
        let outcome = if wrote { "wrote" } else { "unchanged" };
        print_line_to_stdout(&format!("{outcome} {}", path.display()))?;
    }

    let installed = install::run(cwd, &options.install);
    let checked = config::check_all(cwd);

    if !inside_git(cwd) {
        // A note, not an error: the configs and the command are still of use,
        // and `packets start` refuses with the same advice.
        let _ = writeln!(
            std::io::stderr(),
            "note: this folder is not in a git repository; a job needs one for its worktrees \
             and its commit, so run `git init` before the first job"
        );
    }
    installed.and(checked)
}

/// Whether `cwd` is inside a git working tree. A missing `git` counts as no.
fn inside_git(cwd: &Path) -> bool {
    Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(cwd)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}
