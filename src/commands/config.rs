//! Provides `super-code config`, the commands that write, list, resolve and check
//! the purpose configs, to support their owner so that a wrong file is found before a run.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::fields::{field, list_or_dash};
use super::stdout::{print_line_to_stdout, print_to_stdout};
use crate::config::orchestration::{self, Table};
use crate::config::prompt::{self, PromptNotes};
use crate::config::{Agent, Configs, DEFAULT_NAME, file_name};
use crate::error::Error;
use crate::skills;
use crate::vendors::{PROMPT_SLOT, Request};

/// Write, list, resolve or check the configs that say which agent does each purpose.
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
    /// Write the built-in config-default.yaml unless the file is there
    Init,
    /// List every purpose of every config file, one line each
    List,
    /// Show what one purpose resolves to and the vendor command it would run
    Show {
        /// The purpose to resolve
        #[arg(long)]
        purpose: String,
        /// The config to read it from [default: default]
        #[arg(long, value_name = "NAME")]
        config: Option<String>,
    },
    /// Check every config file: keys, purposes, vendors, efforts and skill names
    Check,
}

/// The configs of the project at `cwd`, with the default config written first
/// when it is missing.
///
/// # Errors
/// [`Error::Config`] when the default cannot be written.
pub(super) fn configs_of(cwd: &Path) -> Result<Configs, Error> {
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
pub(super) fn prompt_notes_of(cwd: &Path) -> Result<PromptNotes, Error> {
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
/// missing, and its faults against the purposes of every config.
///
/// # Errors
/// [`Error::Config`] when the file cannot be written, read or parsed.
pub(super) fn orchestration_of(cwd: &Path) -> Result<(Table, Vec<String>), Error> {
    if orchestration::write_default(cwd)? {
        // As for the default config: the file itself is the lasting result.
        let _ = writeln!(
            std::io::stderr(),
            "note: wrote {}, the orchestration table; edit it to change how patterns are chosen",
            orchestration::path(cwd).display()
        );
    }
    let table = Table::load(cwd)?;
    let configs = configs_of(cwd)?;
    let mut purposes = Vec::new();
    for name in configs.names()? {
        // A config that cannot be read is reported by itself.
        purposes.extend(
            configs
                .load(&name)
                .into_iter()
                .flat_map(BTreeMap::into_keys),
        );
    }
    let faults = table.faults(&|purpose| purposes.iter().any(|known| known == purpose));
    Ok((table, faults))
}

/// # Errors
/// [`Error::Config`], [`Error::ConfigsInvalid`] from `check`, and [`Error::Stdout`].
pub fn run(cwd: &Path, options: &ConfigOptions) -> Result<(), Error> {
    match &options.action {
        Action::Init => {
            let configs = Configs::of(cwd);
            let outcome = if configs.write_default()? {
                "wrote"
            } else {
                "unchanged"
            };
            print_line_to_stdout(&format!(
                "{outcome} {}",
                configs.path(DEFAULT_NAME).display()
            ))
        }
        Action::List => list(&configs_of(cwd)?),
        Action::Show { purpose, config } => {
            let config = config.as_deref().unwrap_or(DEFAULT_NAME);
            show(cwd, &configs_of(cwd)?, config, purpose)
        }
        Action::Check => check(cwd, &configs_of(cwd)?),
    }
}

/// Checks every config of the project at `cwd`; shared with `super-code init`.
///
/// # Errors
/// As for `super-code config check`.
pub(super) fn check_all(cwd: &Path) -> Result<(), Error> {
    check(cwd, &configs_of(cwd)?)
}

/// One purpose of one config as a line; shared with `super-code vendors`.
pub(super) fn purpose_line(purpose: &str, agent: &Agent) -> String {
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

fn show(cwd: &Path, configs: &Configs, config: &str, purpose: &str) -> Result<(), Error> {
    let resolved = configs.resolve(config, purpose)?;
    let agent = &resolved.agent;
    let vendor = agent.vendor.vendor();
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| PathBuf::from(cwd));
    let invocation = vendor.invocation(&Request {
        model: Some(&agent.model),
        effort: Some(agent.effort),
        cwd: &cwd,
        session: None,
        answer_schema: None,
        no_subagents: false,
    });
    let mut command = vec![vendor.facts().binary.to_owned()];
    command.extend(invocation.args);
    let lines = [
        [
            purpose_line(purpose, agent),
            field("config", &resolved.config),
            field("config_file", &resolved.file),
        ]
        .join(" "),
        field("command", &command.join(" ")),
        format!(
            "prompt: {PROMPT_SLOT} is the caller's prompt{}",
            if agent.skills.is_empty() {
                ""
            } else {
                ", after a preface that names each skill's SKILL.md"
            }
        ),
    ];
    print_to_stdout(&(lines.join("\n") + "\n"))
}

/// Checks each file by itself, so one wrong file does not hide the next.
fn check(cwd: &Path, configs: &Configs) -> Result<(), Error> {
    let mut invalid = 0;
    let table = file_name(orchestration::NAME);
    match orchestration_of(cwd) {
        Ok((_, faults)) if faults.is_empty() => print_line_to_stdout(&format!("ok {table}"))?,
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
