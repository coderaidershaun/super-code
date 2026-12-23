//! Provides `super-code halt`, which raises, shows and clears halts, to support a
//! fail-fast workflow so that an agent can stop all work and only a person restarts it.

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use crate::commands::fields::{field, optional_field};
use crate::commands::stdout::print_to_stdout;
use crate::commands::store_options::StoreOptions;
use crate::error::Error;
use crate::halt;
use crate::store::OpenHalt;

/// Raise, show or clear a halt: a stop of all work on a fault of the workflow itself.
#[derive(clap::Args)]
#[command(after_help = "\
While a halt is open, every command that starts work refuses with the line
`super-code HALT: <code>: <message>` on stderr and exit status 3, and every running run is
stopped within about a second. A failed check of the work is not a halt; a fault of the
workflow is, such as a skill that does not exist.

An agent raises a halt with `halt raise`. Only a person at a terminal clears it: `halt clear`
needs a terminal on stdin and the halt's code typed back.")]
pub struct HaltOptions {
    #[command(subcommand)]
    action: Action,

    #[command(flatten)]
    store: StoreOptions,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Print the open halts, one line each
    Show {
        /// Also print the halts that were cleared
        #[arg(long)]
        all: bool,
    },
    /// Stop all work: record a halt, print its line and exit 3
    Raise {
        /// Lowercase words joined by hyphens, such as skill-missing
        #[arg(value_parser = code_name)]
        code: String,
        /// One line that says what is wrong and what a person must do
        message: String,
    },
    /// Clear the open halts with a code, after the person types the code back
    Clear {
        /// The code to clear [default: the code of the only open halt]
        code: Option<String>,
    },
}

fn code_name(text: &str) -> Result<String, String> {
    if halt::is_code(text) {
        return Ok(text.to_owned());
    }
    Err("a halt code is lowercase words joined by hyphens, such as skill-missing".to_owned())
}

/// # Errors
/// [`Error::Halted`] for `raise`, [`Error::HaltClear`] when a halt cannot be
/// cleared, and the errors of the store and of stdout.
pub fn run(cwd: &Path, options: &HaltOptions) -> Result<(), Error> {
    let store = options.store.open(cwd)?;
    match &options.action {
        Action::Show { all } => {
            let lines: String = store
                .halts(*all)?
                .iter()
                .map(|halt| halt_line(halt) + "\n")
                .collect();
            print_to_stdout(&lines)
        }
        Action::Raise { code, message } => {
            let message = message.replace(['\r', '\n'], " ");
            Err(halt::raise(&store, code, message.trim()))
        }
        Action::Clear { code } => {
            let open = store.halts(false)?;
            let code = chosen_code(&open, code.as_deref())?;
            confirm_at_terminal(&code)?;
            let mut cleared = Vec::new();
            for halt in open.iter().filter(|halt| halt.code == code) {
                if store.clear_halt(halt.id)? {
                    cleared.push(halt.id.to_string());
                }
            }
            print_to_stdout(&format!(
                "{} {}\n",
                field("cleared", &code),
                field("halts", &cleared.join(","))
            ))
        }
    }
}

/// The one line of a halt in `halt show` and `watch`.
pub(in crate::commands) fn halt_line(halt: &OpenHalt) -> String {
    [
        field("halt", &halt.code),
        field("message", &halt.message),
        optional_field("raised_by_run", halt.raised_by_run.as_ref()),
        field("raised_at", &halt.raised_at),
        optional_field("cleared_at", halt.cleared_at.as_ref()),
    ]
    .join(" ")
}

fn chosen_code(open: &[OpenHalt], given: Option<&str>) -> Result<String, Error> {
    let mut codes: Vec<&str> = open.iter().map(|halt| halt.code.as_str()).collect();
    codes.sort_unstable();
    codes.dedup();
    match (given, codes.as_slice()) {
        (_, []) => Err(Error::HaltClear {
            reason: "no halt is open".to_owned(),
        }),
        (Some(code), _) if codes.contains(&code) => Ok(code.to_owned()),
        (Some(code), _) => Err(Error::HaltClear {
            reason: format!(
                "no open halt has the code {code}; open: {}",
                codes.join(", ")
            ),
        }),
        (None, [only]) => Ok((*only).to_owned()),
        (None, _) => Err(Error::HaltClear {
            reason: format!("several halts are open; name one: {}", codes.join(", ")),
        }),
    }
}

/// A halt is cleared by a person, not an agent: an agent's shell has no
/// terminal on stdin, and the person types the code back.
fn confirm_at_terminal(code: &str) -> Result<(), Error> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return Err(Error::HaltClear {
            reason: "only a person at a terminal can clear a halt; run this command in a terminal"
                .to_owned(),
        });
    }
    let mut stderr = std::io::stderr();
    // The question is a courtesy; the person can type the code without it.
    let _ =
        write!(stderr, "Type the code to clear the halt ({code}): ").and_then(|()| stderr.flush());
    let mut typed = String::new();
    stdin
        .lock()
        .read_line(&mut typed)
        .map_err(|source| Error::PromptStdin { source })?;
    if typed.trim() == code {
        return Ok(());
    }
    Err(Error::HaltClear {
        reason: "the code typed does not match; the halt stays open".to_owned(),
    })
}
