//! Provides `super-code config`, the commands that list and check the purpose
//! configs, to support their owner so that a wrong file is found before a run.

use std::io::Write;
use std::path::Path;

use crate::commands::fields::{field, list_or_dash};
use crate::commands::stdout::{print_line_to_stdout, print_to_stdout};
use crate::config::orchestration::{self, Table};
use crate::config::prompt::{self, PromptNotes};
use crate::config::{Agent, Configs, DEFAULT_NAME, file_name, policy};
use crate::error::Error;
use crate::skills;

/// List or check the configs that say which agent does each purpose.
#[derive(clap::Args)]
#[command(
    after_help = "A config is .super-code/config-<name>.yaml: a map of purpose to \
                        vendor, model, effort and skills. config-default.yaml always exists; \
                        a command that finds it missing writes the built-in one and says so. \
                        A named config holds only the purposes that differ from the default."
)]
pub struct ConfigOptions {
    #[command(subcommand)]
    action: Action,
}

#[derive(clap::Subcommand)]
enum Action {
    /// List every purpose of every config file, one line each
    List,
    /// Check every config file: keys, purposes, vendors, efforts and skill names
    Check,
}

/// The configs of the project at `cwd`, with the default config written first
/// when it is missing.
///
/// # Errors
/// [`Error::Config`] when the default cannot be written.
pub(in crate::commands) fn configs_of(cwd: &Path) -> Result<Configs, Error> {
    let configs = Configs::of(cwd);
    if configs.write_default()? {
        // The file is the result of this step, so a stderr that cannot be
        // written to loses nothing that the next command would not show.
        let _ = writeln!(
            std::io::stderr(),
            "note: wrote {}, the default config; edit it to choose the agents",
            configs.path(DEFAULT_NAME).display()
        );
    }
    Ok(configs)
}

/// The prompt notes of the project at `cwd`, with the built-in file written
/// first when it is missing.
///
/// # Errors
/// [`Error::Config`] when the file cannot be written, read or understood.
pub(in crate::commands) fn prompt_notes_of(cwd: &Path) -> Result<PromptNotes, Error> {
    if prompt::write_default(cwd)? {
        // As for the default config: the file itself is the lasting result.
        let _ = writeln!(
            std::io::stderr(),
            "note: wrote {}, the prompt notes; edit them to change how prompts are fitted",
            prompt::path(cwd).display()
        );
    }
    Ok(PromptNotes::load(cwd)?)
}

/// The orchestration table of the project at `cwd`, written first when it is
/// missing, and its faults.
///
/// # Errors
/// [`Error::Config`] when the file cannot be written, read or parsed.
pub(in crate::commands) fn orchestration_of(cwd: &Path) -> Result<(Table, Vec<String>), Error> {
    if orchestration::write_default(cwd)? {
        // As for the default config: the file itself is the lasting result.
        let _ = writeln!(
            std::io::stderr(),
            "note: wrote {}, the orchestration table; edit it to change the limits of every job",
            orchestration::path(cwd).display()
        );
    }
    let table = Table::load(cwd)?;
    let faults = table.faults();
    Ok((table, faults))
}

/// # Errors
/// [`Error::Config`], [`Error::ConfigsInvalid`] from `check`, and [`Error::Stdout`].
pub fn run(cwd: &Path, options: &ConfigOptions) -> Result<(), Error> {
    match &options.action {
        Action::List => list(&configs_of(cwd)?),
        Action::Check => {
            let configs = configs_of(cwd)?;
            check(cwd, &configs)?;
            // A missing named profile no longer appears in the directory
            // listing. Init itself can repair or replace this selection.
            let active = super::profile::inherited(cwd, None)?;
            if active != DEFAULT_NAME {
                configs.load(&active)?;
            }
            Ok(())
        }
    }
}

/// Checks every config of the project at `cwd`; shared with `super-code init`.
///
/// # Errors
/// As for `super-code config check`.
pub(in crate::commands) fn check_all(cwd: &Path) -> Result<(), Error> {
    check(cwd, &configs_of(cwd)?)
}

/// One purpose of one config as a line; shared with `super-code vendors`.
pub(in crate::commands) fn purpose_line(purpose: &str, agent: &Agent) -> String {
    [
        field("purpose", purpose),
        field("vendor", agent.vendor.as_str()),
        field("model", &agent.model),
        field("effort", agent.effort.as_str()),
        field("skills", &list_or_dash(&agent.skills)),
    ]
    .join(" ")
}

fn list(configs: &Configs) -> Result<(), Error> {
    let mut lines = String::new();
    for name in configs.names()? {
        for (purpose, agent) in configs.load(&name)? {
            lines += &format!(
                "{} {}\n",
                field("config", &name),
                purpose_line(&purpose, &agent)
            );
        }
    }
    print_to_stdout(&lines)
}

/// Refuses a skill a concern lists that the library does not hold: the library
/// is renamed and restructured apart from the table.
fn concern_skills(table: &Table) -> Result<(), skills::SkillsError> {
    let mut named: Vec<String> = table
        .clean()
        .concerns
        .into_iter()
        .flat_map(|concern| concern.skills)
        .collect();
    named.sort();
    named.dedup();
    skills::check_names(&named)
}

/// Checks each file by itself, so one wrong file does not hide the next.
fn check(cwd: &Path, configs: &Configs) -> Result<(), Error> {
    let mut invalid = 0;
    let table = file_name(orchestration::NAME);
    let read = orchestration_of(cwd).map(|(table_read, mut faults)| {
        if faults.is_empty()
            && let Err(error) = concern_skills(&table_read)
        {
            let text = format!("{:#}", anyhow::Error::new(error)).replace(['\r', '\n'], " ");
            faults.push(format!("clean.concerns: {text}"));
        }
        (table_read, faults)
    });
    match read {
        Ok((table_read, faults)) if faults.is_empty() => {
            print_line_to_stdout(&format!("ok {table}"))?;
            let ignored = table_read.ignored_keys();
            if !ignored.is_empty() {
                let _ = writeln!(
                    std::io::stderr(),
                    "note: {table} still has {}, which policy.md and clean.concerns now decide; they are ignored",
                    ignored.join(", ")
                );
            }
        }
        Ok((_, faults)) => {
            invalid += 1;
            let _ = writeln!(std::io::stderr(), "invalid {table}: {}", faults.join("; "));
        }
        Err(error) => {
            invalid += 1;
            let text = format!("{:#}", anyhow::Error::new(error)).replace(['\r', '\n'], " ");
            let _ = writeln!(std::io::stderr(), "invalid {table}: {text}");
        }
    }
    if policy::write_default(cwd, false)? == policy::Written::Wrote {
        let _ = writeln!(
            std::io::stderr(),
            "note: wrote {}, the policy; edit it to change how orchestrators work",
            policy::path(cwd).display()
        );
    }
    match policy::faults(&policy::text(cwd)).as_slice() {
        [] => print_line_to_stdout(&format!("ok {}", policy::FILE))?,
        faults => {
            invalid += 1;
            let _ = writeln!(
                std::io::stderr(),
                "invalid {}: {}",
                policy::FILE,
                faults.join("; ")
            );
        }
    }
    for name in configs.names()? {
        let checked = configs.load(&name).map_err(Error::from).and_then(|agents| {
            let mut skills: Vec<String> = agents
                .values()
                .flat_map(|agent| agent.skills.clone())
                .collect();
            skills.sort();
            skills.dedup();
            skills::check_names(&skills)?;
            Ok(agents.len())
        });
        match checked {
            Ok(purposes) => {
                print_line_to_stdout(&format!("ok {} purposes={purposes}", file_name(&name)))?;
            }
            Err(error) => {
                invalid += 1;
                let text = format!("{:#}", anyhow::Error::new(error)).replace(['\r', '\n'], " ");
                // The count of invalid files is also the command's error.
                let _ = writeln!(std::io::stderr(), "invalid {}: {text}", file_name(&name));
            }
        }
    }
    if invalid == 0 {
        return Ok(());
    }
    Err(Error::ConfigsInvalid { count: invalid })
}
