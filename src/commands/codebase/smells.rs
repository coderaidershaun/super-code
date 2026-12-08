//! Provides `super-code smells`, every flag comment left in the source files, to
//! support a person who wants the problems the clean-up labelled and could not
//! resolve, so that all of them are found again in one call.

use std::fs;
use std::path::Path;

use super::language::Language;
use super::walk::{skip_if_denied, visible_entries};
use crate::commands::stdout::print_to_stdout;
use crate::error::Error;
use crate::packets::flags::opening_flag;

/// List every flag comment: `SMELL:`, `SAFETY:`, `WARNING:` and `HAZARD:`
#[derive(clap::Args, Debug)]
#[command(after_help = "\
Reads every source file of the working directory that `codebase` knows by its extension,
skipping dotfiles and gitignored paths. A flag is a comment that opens with the word in
capitals and a colon; a comment that only mentions one is not a flag.

stdout: one line for each flag, `path:line` and the flag's text, then `Flags: <count>`.
Exits 0 whatever the count.")]
pub struct SmellsOptions {}

/// # Errors
/// [`Error::Walk`] when the walk fails, [`Error::Io`] when a source file
/// cannot be read for a reason other than its permissions, and the errors
/// of stdout.
pub fn run(cwd: &Path, _options: SmellsOptions) -> Result<(), Error> {
    let mut flags = String::new();
    let mut count = 0;
    for entry in visible_entries(cwd) {
        let entry = entry?;
        let path = entry.path();
        let is_source =
            entry.file_type().is_some_and(|kind| kind.is_file()) && Language::of(path).is_some();
        if !is_source {
            continue;
        }
        let Some(bytes) = skip_if_denied(path, fs::read(path))? else {
            continue;
        };
        let shown = path.strip_prefix(cwd).unwrap_or(path).display();
        // Text that is not UTF-8 must not fail the whole command.
        let text = String::from_utf8_lossy(&bytes);
        for (index, line) in text.lines().enumerate() {
            if let Some(flag) = opening_flag(line) {
                flags.push_str(&format!("{shown}:{} {flag}\n", index + 1));
                count += 1;
            }
        }
    }
    print_to_stdout(&format!("{flags}Flags: {count}\n"))
}
