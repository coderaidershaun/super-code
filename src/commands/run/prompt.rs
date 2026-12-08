//! Provides the prompt of a run from wherever the caller put it, to support long
//! prompts so that a caller never has to quote one into a command line.

use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::Path;

use crate::error::Error;

/// The prompt from `--prompt-file`, else from the argument, else from stdin.
/// An argument of `-` also means stdin.
///
/// # Errors
/// [`Error::Io`] or [`Error::PromptStdin`] if it cannot be read, and
/// [`Error::NoPrompt`] if it is empty or stdin is a terminal.
pub(in crate::commands) fn read_prompt(
    argument: Option<&str>,
    file: Option<&Path>,
) -> Result<String, Error> {
    let prompt = match (file, argument) {
        (Some(path), _) => fs::read_to_string(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?,
        (None, Some(text)) if text != "-" => text.to_owned(),
        (None, _) => read_stdin()?,
    };
    if prompt.trim().is_empty() {
        return Err(Error::NoPrompt);
    }
    Ok(prompt)
}

fn read_stdin() -> Result<String, Error> {
    let mut stdin = io::stdin().lock();
    // Reading a terminal would wait for a person who is not there.
    if stdin.is_terminal() {
        return Err(Error::NoPrompt);
    }
    let mut prompt = String::new();
    stdin
        .read_to_string(&mut prompt)
        .map_err(|source| Error::PromptStdin { source })?;
    Ok(prompt)
}
