//! Provides the writing of the `/super-code` command into a project for each vendor's
//! interactive session, a step of `super-code init`, to support one entry point in every harness so
//! that a person starts a job the same way whichever agent they use.

use std::fs;
use std::path::Path;

use super::fields::field;
use super::stdout::print_line_to_stdout;
use crate::error::Error;
use crate::vendors::{HARNESS_ORDER, VendorName};

/// The vendors and `--force` of `super-code init`, for the `/super-code` command it writes.
///
/// Claude Code: .claude/commands/super-code.md, typed as /super-code <request>. It runs
/// `super-code start` before the model reads anything, so the orchestrator receives the fitted
/// request directly.
/// Codex and Antigravity: .agents/skills/super-code/SKILL.md, one file that both read, typed as
/// $super-code <request> in Codex and /super-code <request> in Antigravity. Neither runs a
/// command before the model, so the skill tells the agent to run `super-code start` first.
/// A file that is there and differs from what this super-code writes may hold your changes: it is
/// left as it is, and the command fails, unless --force is given. stdout: one line for each file,
/// wrote, unchanged or replaced, with its path and vendors.
#[derive(clap::Args)]
pub struct InstallOptions {
    /// Only for this vendor; repeat for several [default: claude, codex and agy]
    #[arg(long = "vendor", value_enum, value_name = "VENDOR")]
    vendors: Vec<VendorName>,

    /// Replace a file that differs from what this super-code writes
    #[arg(long)]
    pub(super) force: bool,
}

/// # Errors
/// [`Error::NoEntryPoint`] for a vendor with none, [`Error::EntryChanged`]
/// for each file that differs and was left, and [`Error::Io`].
pub fn run(cwd: &Path, options: &InstallOptions) -> Result<(), Error> {
    let vendors = match options.vendors.is_empty() {
        true => HARNESS_ORDER.into_iter().rev().collect(),
        false => options.vendors.clone(),
    };
    // Several vendors can share one file; it is written once and names them all.
    let mut files: Vec<(&'static str, &'static str, Vec<&'static str>)> = Vec::new();
    for vendor in vendors {
        let harness = vendor.vendor().facts().harness.as_ref();
        let harness = harness.ok_or(Error::NoEntryPoint {
            vendor: vendor.as_str(),
        })?;
        match files
            .iter_mut()
            .find(|(path, ..)| *path == harness.entry_path)
        {
            Some((.., names)) if names.contains(&vendor.as_str()) => {}
            Some((.., names)) => names.push(vendor.as_str()),
            None => files.push((
                harness.entry_path,
                harness.entry_text,
                vec![vendor.as_str()],
            )),
        }
    }

    let mut changed = Vec::new();
    for (relative, text, names) in files {
        let path = cwd.join(relative);
        let io = |source| Error::Io {
            path: path.clone(),
            source,
        };
        let outcome = match fs::read_to_string(&path) {
            Ok(existing) if existing == text => "unchanged",
            Ok(_) if !options.force => {
                changed.push(relative);
                continue;
            }
            Ok(_) => "replaced",
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => "wrote",
            Err(source) => return Err(io(source)),
        };
        if outcome != "unchanged" {
            if let Some(folder) = path.parent() {
                fs::create_dir_all(folder).map_err(io)?;
            }
            fs::write(&path, text).map_err(io)?;
        }
        print_line_to_stdout(
            &[
                outcome.to_owned(),
                field("path", relative),
                field("vendors", &names.join(",")),
            ]
            .join(" "),
        )?;
    }
    match changed.is_empty() {
        true => Ok(()),
        false => Err(Error::EntryChanged {
            paths: changed.join(", "),
        }),
    }
}
