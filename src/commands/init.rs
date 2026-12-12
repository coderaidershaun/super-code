//! Provides `super-code init`, one command that makes a project ready, to support a
//! person's first use so that they need not know which files `/super-code` relies on.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use super::stdout::{print_line_to_stdout, print_to_stdout};
use super::store_options::project_folder;
use super::{config, install};
use crate::config::{Configs, DEFAULT_NAME, is_default_text, orchestration, policy, prompt};
use crate::error::Error;
use crate::packets::git::git_in;
use crate::store::place::{self, SETTINGS_FILE, STORE_VARIABLE};
use crate::store::{DATABASE_FILE, Endpoint, Store};

/// Make this project ready: set where its records go, write the configs and the `/super-code` command, then check them.
#[derive(clap::Args)]
#[command(after_help = "\
In this order: opens the records and makes their tables when they are missing; writes the
default config, the prompt notes, the orchestration table and the policy in .super-code/,
leaving a file that is there as it is (the policy is replaced with --force); writes the
/super-code command for each vendor's interactive session (--vendor, --force); then checks
every config as `super-code config check` does: its keys, purposes, vendors, efforts and skill
names.

The records go to a Postgres database when a URL is set: --database-url, which init keeps in
.super-code/database.yaml where Git never picks it up, else SUPER_CODE_DATABASE_URL (used,
not kept), else the URL init kept before. Any Postgres URL works, such as
postgres://user:password@host:5432/database?sslmode=require. With no URL set they go to
.super-code/runs.db, a SQLite file. A URL that is set and cannot be reached is an error, never
a reason to use the file. Runs recorded in the file before stay there and are not shown
from the database.

It is safe to run again. stdout: one line for each file, wrote, unchanged or replaced, then
one line for each config checked, then, after a blank line, where the default config is and
whether this run wrote it, then where the records are. The models in the default config are
super-code's considered defaults: edit .super-code/config-default.yaml to choose your own.")]
pub struct InitOptions {
    /// Use Codex and Antigravity without Claude. Keeps an existing default and adds a named config
    #[arg(long, value_parser = [crate::config::MIXED_PROFILE])]
    profile: Option<String>,

    /// The Postgres database that keeps this project's records, as a URL; init keeps it for every later command [default: .super-code/runs.db, a SQLite file]
    #[arg(long, value_name = "URL")]
    database_url: Option<String>,

    #[command(flatten)]
    install: install::InstallOptions,
}

/// Every step runs even when an earlier one failed, so that one run shows
/// everything that needs attention.
///
/// # Errors
/// The first of: [`Error::Config`] when a config cannot be written, the errors
/// of the store, of `install` and of writing AGENTS.md, and
/// [`Error::ConfigsInvalid`] from the check.
pub fn run(cwd: &Path, options: &InitOptions) -> Result<(), Error> {
    let database = database(cwd, options.database_url.as_deref());
    let configs = Configs::of(cwd);
    let (name, wrote_config) = if options.profile.is_some() {
        configs.write_mixed()?
    } else {
        (DEFAULT_NAME, configs.write_default()?)
    };
    let written = [
        (wrote_config, configs.path(name)),
        (prompt::write_default(cwd)?, prompt::path(cwd)),
        (orchestration::write_default(cwd)?, orchestration::path(cwd)),
    ];
    for (wrote, path) in written {
        let outcome = if wrote { "wrote" } else { "unchanged" };
        print_line_to_stdout(&format!("{outcome} {}", path.display()))?;
    }
    let policy = policy::write_default(cwd, options.install.force)?;
    print_line_to_stdout(&format!(
        "{} {}",
        policy.as_str(),
        policy::path(cwd).display()
    ))?;

    let installed = install::run(cwd, &options.install);
    let mapped = super::codebase::agents_md::write(cwd);
    let checked = config::check_all(cwd);

    if !inside_git(cwd) {
        let _ = writeln!(
            std::io::stderr(),
            "note: this folder is not in a git repository. The first job will initialize Git here."
        );
    }
    let path = std::path::absolute(configs.path(name)).unwrap_or_else(|_| configs.path(name));
    let connected = database.and_then(connect);
    let said = connected.as_deref().unwrap_or_default();
    let statement = match (options.profile.as_ref(), name) {
        (None, _) => config_statement(&path, wrote_config),
        (Some(_), DEFAULT_NAME) => format!(
            "Codex and Antigravity are the default in {}.\n",
            path.display()
        ),
        (Some(_), _) => format!(
            "Kept the existing default. Use `super-code start --config {name}` to select {}.\n",
            path.display()
        ),
    };
    print_to_stdout(&format!("\n{statement}{said}"))?;
    connected
        .and(installed)
        .and(mapped)
        .and(checked)
        .map(|_| ())
}

/// Where the records go: the database of a URL, kept in the project's own
/// file when given as a flag, else the SQLite file. Prints the line of the
/// file that keeps the URL.
fn database(cwd: &Path, given: Option<&str>) -> Result<Store, Error> {
    let named = project_folder(cwd);
    let store = std::env::var_os(STORE_VARIABLE)
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from);
    let Some(url) = given.map(str::trim).filter(|url| !url.is_empty()) else {
        return Store::open(place::locate(&named, None, store.as_deref())?);
    };
    // Refused before it is kept: a URL that cannot be read is never written.
    Endpoint::parse(url).map_err(|reason| Error::DatabaseUrl { reason })?;
    let folder = place::real_folder(&named)?;
    let outcome = match place::saved_url(&folder)? {
        None => "wrote",
        Some(before) if before == url => "unchanged",
        Some(_) => "replaced",
    };
    place::save_url(&folder, url)?;
    print_line_to_stdout(&format!(
        "{outcome} {}",
        named.join(SETTINGS_FILE).display()
    ))?;
    Store::open(place::locate(&folder, None, None)?)
}

/// The plain statement of where the records are: the database, its schema
/// and that it works, or the SQLite file and how to use a database instead.
fn connect(store: Store) -> Result<String, Error> {
    let project = store.project();
    let Some(schema) = store.schema()? else {
        return Ok(format!(
            "Records are kept in {}, as repo {}. To use a Postgres database instead: \
             super-code init --database-url <url>\n",
            store.shown(),
            project.repo
        ));
    };
    let mut said = format!(
        "Database: {}, schema {schema}: connected. This project's runs are recorded there as \
         repo {} on host {}.\n",
        store.shown(),
        project.repo,
        project.host
    );
    if std::env::var_os(STORE_VARIABLE).is_some_and(|folder| !folder.is_empty()) {
        said.push_str("SUPER_CODE_STORE is set too; the database URL wins over it.\n");
    }
    let file = store.folder().join(DATABASE_FILE);
    if file.exists() {
        said.push_str(&format!(
            "Earlier runs stay in {} and are not shown from the database.\n",
            file.display()
        ));
    }
    Ok(said)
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
