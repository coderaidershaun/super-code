//! Provides vendor entry files, to support project setup so that each installed host can start
//! the same workflow.

use std::fs;
use std::path::Path;

use crate::commands::fields::field;
use crate::commands::stdout::print_line_to_stdout;
use crate::error::Error;
use crate::vendors::{HARNESS_ORDER, VendorName};

/// The vendors and `--force` of `super-code init` for both interactive commands.
///
/// Claude Code: .claude/commands/super-code.md, typed as /super-code <request>. It runs
/// `super-code start` before the model reads anything, so the orchestrator receives the fitted
/// request directly.
/// Codex and Antigravity: .agents/skills/super-code/SKILL.md, one file that both read, typed as
/// $super-code <request> in Codex and /super-code <request> in Antigravity. Neither runs a
/// command before the model, so the skill tells the agent to run `super-code start` first.
/// Refresh an untouched generated entry. An edited file requires explicit
/// replacement with --force. Print the outcome, path and vendors for each file.
#[derive(clap::Args)]
pub(super) struct InstallOptions {
    /// Only for this vendor; repeat for several [default: claude, codex and agy]
    #[arg(long = "vendor", value_enum, value_name = "VENDOR")]
    vendors: Vec<VendorName>,

    /// Replace a file that differs from what this super-code writes
    #[arg(long)]
    pub(super) force: bool,
}

impl InstallOptions {
    pub(super) fn vendors(&self, selected: Option<VendorName>) -> Vec<VendorName> {
        if !self.vendors.is_empty() {
            return self.vendors.clone();
        }
        match selected {
            Some(vendor) => vec![vendor],
            None => HARNESS_ORDER.into_iter().rev().collect(),
        }
    }
}

/// Fingerprints of complete previous entries. Even one changed byte
/// protects a project's customized instructions from automatic replacement.
fn previous_entry(path: &str, text: &str) -> bool {
    let expected: &[&str] = match path {
        crate::vendors::AGENTS_SKILL_PATH => &[
            "2fd335c3a588f952507b82d0f8da8d1b47947103e0b91e92e90d7c8aca5d0cca",
            "f23ee867f171a78cc194bd67ec67f866e61674bd2c6566a6cd5164f91f23c149",
            "23efae5da57b33f35537e43c2e4cbc5b1bc4c6848599e4644768d897766f69c3",
            "c577ebac15d42e12a1fe5194002502b02962fca6e0e3694457e7a140cc3f967b",
            "27db2b849326bc3a7d8680193f2642bc28c5a5970f2bfbe85385516151e9405e",
        ],
        ".claude/commands/super-code.md" => &[
            "cf9925500970554da330b5c1f62051d14fca72d63d4178fce60270c3be3efd44",
            "c9bc12ef0de223765ad5c14b0a88e7e624d5172aa99336ccced1e5e4f7de4576",
            "d68af11de344c8fadde9b8684fc1def070c964dac0c0d8003460648b5b14c7b3",
            "0430f27cb19ad8ee45ac6b44ad46721d5fe64d2ae2359824535f7c75eceeb54b",
            "fb05da408c20ae0ced5953fd15677fecf2286d4eb3a6dc444949eba9cebc7274",
        ],
        crate::vendors::AGENTS_MASTER_PATH => &[
            "9ae8e9f48c89ed288e86c86b53158881ee54977d0e9a7ae56e9e74918aefcfc9",
            "ed16ec46befa8860415429c3ba105227c035603db6388c2d310aa3f1d05233ba",
            "883087206684781fd6d3221b9df0987d1a94ae75e2d1af76ac35dfafa9109abc",
        ],
        ".claude/commands/super-master.md" => &[
            "52a9fe299521076a6b56a4e17acc3a5e0235b2fa6d9af8a74f6661d314037818",
            "49e2a5ac3ea31ee9c1778eb2f89ed6cb0ed1fb6b005f82bef857525c1a5e3c88",
            "ed777b3f4ca38275ec1d48982e676bee479c225c38203a75f33f93181fe74297",
        ],
        _ => return false,
    };
    expected.contains(&crate::packets::sha256(text.as_bytes()).as_str())
}

/// # Errors
/// [`Error::NoEntryPoint`] for a vendor with none, [`Error::EntryChanged`]
/// for each file that differs and was left, and [`Error::Io`].
pub(super) fn run(
    cwd: &Path,
    options: &InstallOptions,
    vendors: &[VendorName],
) -> Result<(), Error> {
    // Several vendors can share one file; it is written once and names them all.
    let mut files: Vec<(&'static str, &'static str, Vec<&'static str>)> = Vec::new();
    for vendor in vendors {
        let harness = vendor.vendor().facts().harness.as_ref();
        let harness = harness.ok_or(Error::NoEntryPoint {
            vendor: vendor.as_str(),
        })?;
        for (path, text) in [
            (harness.entry_path, harness.entry_text),
            (harness.master_path, harness.master_text),
        ] {
            match files.iter_mut().find(|(file, ..)| *file == path) {
                Some((.., names)) if names.contains(&vendor.as_str()) => {}
                Some((.., names)) => names.push(vendor.as_str()),
                None => files.push((path, text, vec![vendor.as_str()])),
            }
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
            Ok(existing) if !options.force && !previous_entry(relative, &existing) => {
                changed.push(relative);
                continue;
            }
            Ok(_) => "replaced",
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => "wrote",
            Err(source) => return Err(io(source)),
        };
        if outcome != "unchanged" {
            crate::commands::links::check_destination(cwd, &path)?;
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
