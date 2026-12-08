//! Provides `super-code init`, one command that makes a project ready, to support a
//! person's first use so that they need not know which files `/super-code` relies on.

use std::fs;
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::Stdio;

use super::stdout::{print_line_to_stdout, print_to_stdout};
use super::store_options::project_folder;
use super::{config, install};
use crate::config::{Configs, DEFAULT_NAME, is_default_text, orchestration, prompt};
use crate::error::Error;
use crate::packets::git::git_in;
use crate::store::place::{self, SETTINGS_FILE, URL_VARIABLE};
use crate::store::{Endpoint, Store};

/// Make this project ready: connect its database, write the configs and the `/super-code` command, then check them.
#[derive(clap::Args)]
#[command(after_help = "\
In this order: keeps --database-url in .super-code/database.yaml, which Git never picks up,
connects, and makes the tables when they are missing; writes the default config, the prompt
notes and the orchestration table in .super-code/, leaving a file that is there as it is;
writes the /super-code command for each vendor's interactive session (--vendor, --force);
then checks every config as `super-code config check` does: its keys, purposes, vendors,
efforts and skill names.

The database is the first of: --database-url, SUPER_CODE_DATABASE_URL (used, not kept), the
URL init kept before, and a question when a person is at the terminal. Any Postgres URL
works, such as postgres://user:password@host:5432/database?sslmode=require.

It is safe to run again. stdout: one line for each file, wrote, unchanged or replaced, then
one line for each config checked, then, after a blank line, the database in use, where the
default config is and whether this run wrote it. The models in the default config are
super-code's considered defaults: edit .super-code/config-default.yaml to choose your own.")]
pub struct InitOptions {
    /// The Postgres database that keeps this project's records, as a URL; init keeps it for every later command
    #[arg(long, value_name = "URL")]
    database_url: Option<String>,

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
    let database = database(cwd, options.database_url.as_deref());
    let configs = Configs::of(cwd);
    let wrote_config = configs.write_default()?;
    let written = [
        (wrote_config, configs.path(DEFAULT_NAME)),
        (prompt::write_default(cwd)?, prompt::path(cwd)),
        (orchestration::write_default(cwd)?, orchestration::path(cwd)),
    ];
    for (wrote, path) in written {
        let outcome = if wrote { "wrote" } else { "unchanged" };
        print_line_to_stdout(&format!("{outcome} {}", path.display()))?;
    }

    let installed = install::run(cwd, &options.install);
    super::codebase::agents_md::write(cwd)?;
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
    let path = std::path::absolute(configs.path(DEFAULT_NAME))
        .unwrap_or_else(|_| configs.path(DEFAULT_NAME));
    let connected = database.and_then(connect);
    let said = connected.as_deref().unwrap_or_default();
    print_to_stdout(&format!(
        "\n{said}{}",
        config_statement(&path, wrote_config)
    ))?;
    connected.and(installed).and(checked).map(|_| ())
}

/// The database URL, kept in the project's own file when it was given or
/// asked for; prints the line of that file.
fn database(cwd: &Path, given: Option<&str>) -> Result<Store, Error> {
    let named = project_folder(cwd);
    let folder = place::real_folder(&named)?;
    let from_variable = std::env::var(URL_VARIABLE)
        .ok()
        .filter(|url| !url.trim().is_empty());
    let saved = place::saved_url(&folder)?;
    let url = match (given, from_variable, &saved) {
        (Some(url), _, _) => url.trim().to_owned(),
        (None, Some(url), _) => return Store::open(place::locate(&folder, Some(&url))?),
        (None, None, Some(url)) => url.clone(),
        (None, None, None) => ask_for_url()?,
    };
    // Refused before it is kept: a URL that cannot be read is never written.
    Endpoint::parse(&url).map_err(|reason| Error::DatabaseUrl { reason })?;
    let outcome = match saved {
        None => "wrote",
        Some(before) if before == url => "unchanged",
        Some(_) => "replaced",
    };
    place::save_url(&folder, &url)?;
    print_line_to_stdout(&format!(
        "{outcome} {}",
        named.join(SETTINGS_FILE).display()
    ))?;
    Store::open(place::locate(&folder, None)?)
}

/// Asks the person at the terminal for the URL; with no one there, says how to give it.
fn ask_for_url() -> Result<String, Error> {
    let stdin = std::io::stdin();
    let refused = || Error::NoDatabase {
        file: Path::new(".super-code").join(SETTINGS_FILE),
    };
    if !stdin.is_terminal() {
        return Err(refused());
    }
    let mut stderr = std::io::stderr();
    let _ = write!(
        stderr,
        "Postgres URL for this project's records (postgres://user:password@host:5432/database): "
    )
    .and_then(|()| stderr.flush());
    let mut typed = String::new();
    stdin
        .lock()
        .read_line(&mut typed)
        .map_err(|source| Error::PromptStdin { source })?;
    let typed = typed.trim();
    if typed.is_empty() {
        return Err(refused());
    }
    Ok(typed.to_owned())
}

/// The plain statement of the database in use: where, which schema, and that it works.
fn connect(store: Store) -> Result<String, Error> {
    let schema = store.schema()?;
    Ok(format!(
        "Database: {}, schema {schema}: connected. This project's runs are recorded there as {}.\n",
        store.endpoint(),
        store.project_name()
    ))
}

/// The plain statement that ends `init`: which file holds the models, whether
/// this run wrote it, and that the person checks it before the first job.
fn config_statement(path: &Path, wrote: bool) -> String {
    let origin = match (wrote, fs::read_to_string(path)) {
        (true, _) => "super-code init created it just now, with super-code's default models.",
        (false, Ok(text)) if is_default_text(&text) => {
            "It was there already, and still holds super-code's default models."
        }
        (false, _) => "It was there already, and differs from super-code's defaults.",
    };
    format!(
        "Config file: {}\n{origin}\nIt gives each kind of work a vendor, a model and an effort. \
         Check that you are happy with them before your first job; each job shows them again \
         as its build starts.\n",
        path.display()
    )
}

/// Whether `cwd` is inside a git working tree. A missing `git` counts as no.
fn inside_git(cwd: &Path) -> bool {
    git_in(cwd)
        .args(["rev-parse", "--is-inside-work-tree"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}
