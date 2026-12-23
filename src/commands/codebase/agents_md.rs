//! Provides project instructions for agents, to support code discovery so that agents consult
//! the map and follow the implementation.

use std::fs;
use std::path::Path;

use clap::{Args, Command, ValueEnum};

use super::language::Language;
use super::{CodebaseOptions, SmellsOptions};
use crate::commands::stdout::print_line_to_stdout;
use crate::error::Error;

const AGENTS_FILE: &str = "AGENTS.md";
const CLAUDE_FILE: &str = "CLAUDE.md";
/// Claude Code reads CLAUDE.md, not AGENTS.md; this line brings the other in.
const IMPORT: &str = "@AGENTS.md";
const START: &str = "<!-- super-code:codebase -->";
const END: &str = "<!-- /super-code:codebase -->";

/// The help clap gives an argument or a command, to go mid-sentence: no
/// capital first letter and no full stop.
fn help(command: &Command, id: &str) -> String {
    let text = match id {
        "" => command.get_about().map(ToString::to_string),
        id => command
            .get_arguments()
            .find(|arg| arg.get_id() == id)
            .and_then(|arg| arg.get_help().map(ToString::to_string)),
    };
    let text = text.unwrap_or_default();
    let text = text.trim_end_matches('.');
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_lowercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The block, from the commands' own help so the two cannot disagree.
#[must_use]
pub fn block() -> String {
    let codebase = CodebaseOptions::augment_args(Command::new("codebase"));
    let smells = SmellsOptions::augment_args(Command::new("smells"));
    let languages: Vec<String> = Language::value_variants()
        .iter()
        .filter_map(|language| language.to_possible_value())
        .map(|value| value.get_name().to_owned())
        .collect();
    format!(
        "{START}
Where this file or a skill disagrees with the code, the code is right: follow the code, and report the conflict.

## Codebase map

Run one of these before you search the tree by hand. Each prints a tree of the working directory and skips the files git ignores.

- `super-code codebase`: every file.
- `super-code codebase --only code`: only source files ({languages}).
- `super-code codebase --only rust`: only one of those languages.
- `super-code codebase --with-context`: {with_context}.
- `super-code codebase --only code --with-context`: the source files and what each is for. Start here.

`--for-human`: {for_human}, for example `super-code codebase --for-human --only code --with-context`.

Every source file opens with a comment of one or two lines that says what the file is for. A file with no sentence after its name in the tree is missing it.

## Code smells

- `super-code smells`: {smells_about}; one `path:line` and the flag's text each, then the count.
{END}
",
        languages = languages.join(", "),
        with_context = help(&codebase, "has_context"),
        for_human = help(&codebase, "is_for_human"),
        smells_about = help(&smells, ""),
    )
}

/// Writes the block into AGENTS.md: the file is made when missing, the block
/// replaced when there, and put on top otherwise; nothing else of the file
/// changes. Then CLAUDE.md is made to import AGENTS.md, when it does not.
///
/// # Errors
/// [`Error::Io`] and [`Error::Stdout`].
pub fn write(cwd: &Path) -> Result<(), Error> {
    write_agents(cwd)?;
    let agents = cwd.join(AGENTS_FILE);
    let claude = cwd.join(CLAUDE_FILE);
    let same_file =
        fs::canonicalize(&claude).ok() == fs::canonicalize(&agents).ok() && claude.exists();
    let old = read(&claude)?;
    let new = match &old {
        _ if same_file => return Ok(()),
        None => format!("{IMPORT}\n"),
        Some(text) if text.lines().any(|line| line.trim() == IMPORT) => text.clone(),
        Some(text) if text.is_empty() || text.ends_with('\n') => format!("{text}\n{IMPORT}\n"),
        Some(text) => format!("{text}\n\n{IMPORT}\n"),
    };
    report(&claude, old.as_deref(), &new, false)
}

pub(in crate::commands) fn write_agents(cwd: &Path) -> Result<(), Error> {
    let agents = cwd.join(AGENTS_FILE);
    let block = block();
    let old = read(&agents)?;
    let new = match &old {
        None => block.clone(),
        Some(text) => match (text.find(START), text.find(END)) {
            (Some(start), Some(end)) if start < end => {
                let kept_after = &text[end + END.len()..];
                format!(
                    "{}{}{kept_after}",
                    &text[..start],
                    block.trim_end_matches('\n')
                )
            }
            // A start with no end is left as it is: replacing to the end of
            // the file could remove the person's own text.
            (Some(_), _) => text.clone(),
            _ => format!("{block}\n{text}"),
        },
    };
    report(
        &agents,
        old.as_deref(),
        &new,
        old.as_deref().is_some_and(|text| text.contains(START)),
    )
}

fn read(path: &Path) -> Result<Option<String>, Error> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Writes `new` when it differs from `old`, and prints `wrote`, `replaced`
/// (`replacing` a block that was there) or `unchanged` with the path.
fn report(path: &Path, old: Option<&str>, new: &str, replacing: bool) -> Result<(), Error> {
    let outcome = match old {
        Some(old) if old == new => "unchanged",
        _ => {
            if crate::commands::links::is_symlink(path) {
                return Err(Error::SymbolicLink {
                    path: path.to_path_buf(),
                });
            }
            fs::write(path, new).map_err(|source| Error::Io {
                path: path.to_path_buf(),
                source,
            })?;
            if replacing { "replaced" } else { "wrote" }
        }
    };
    print_line_to_stdout(&format!("{outcome} {}", path.display()))
}
