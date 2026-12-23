//! Provides `super-code init`, one command that makes a project ready, to support a
//! person's first use so that they need not know which files `/super-code` relies on.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use super::{config, install};
use crate::commands::stdout::{print_line_to_stdout, print_to_stdout};
use crate::commands::store_options::project_folder;
use crate::config::{
    Configs, DEFAULT_NAME, Preset, is_default_text, orchestration, policy, prompt,
};
use crate::error::Error;
use crate::packets::git::git_in;
use crate::store::place::{self, SETTINGS_FILE, STORE_VARIABLE};
use crate::store::{DATABASE_FILE, Endpoint, Store};
use crate::vendors::VendorName;

/// Make this project ready: set where its records go, write the configs and the `/super-code` command, then check them.
#[derive(clap::Args)]
#[command(after_help = "\
A fresh project mixes Codex, Claude and Antigravity. Choose one provider to route every
purpose to it and install its entry. A different preset is installed alongside an existing
default and selected locally for new work. --vendor controls entry installation separately.

Init creates missing config files and recording tables. It installs the interactive entry
and checks every config with `super-code config check`. An unmodified 0.2.0 entry is
refreshed automatically. --force can replace edited entries and policy. Routing files
are preserved. A bare init restores mixed routing after a generated
provider profile or the original Claude default. A customized default remains yours.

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
    /// Use only Codex for every route
    #[arg(long, group = "routing")]
    codex: bool,

    /// Use only Claude Code for every route
    #[arg(long, group = "routing")]
    claude: bool,

    /// Use only Antigravity for every route
    #[arg(long, group = "routing")]
    agy: bool,

    /// Use Codex and Antigravity without Claude. Keeps an existing default and adds a named config
    #[arg(long, group = "routing", value_parser = [crate::config::MIXED_PROFILE])]
    profile: Option<String>,

    /// The Postgres database that keeps this project's records, as a URL; init keeps it for every later command [default: .super-code/runs.db, a SQLite file]
    #[arg(long, value_name = "URL")]
    database_url: Option<String>,

    #[command(flatten)]
    install: install::InstallOptions,
}

impl InitOptions {
    fn preset(&self) -> Option<Preset> {
        if self.codex {
            Some(Preset::Codex)
        } else if self.claude {
            Some(Preset::Claude)
        } else if self.agy {
            Some(Preset::Agy)
        } else {
            self.profile.as_ref().map(|_| Preset::CodexAgy)
        }
    }
}

/// Every step runs even when an earlier one failed, so that one run shows
/// everything that needs attention.
///
/// # Errors
/// The first of: [`Error::Config`] when a config cannot be written, the errors
/// of the store, of `install` and of writing AGENTS.md, and
/// [`Error::ConfigsInvalid`] from the check.
pub fn run(cwd: &Path, options: &InitOptions) -> Result<(), Error> {
    let folder = cwd.join(crate::config::FOLDER);
    crate::commands::links::check_destination(cwd, &folder.join(".gitignore"))?;
    for path in [
        policy::path(cwd),
        prompt::path(cwd),
        orchestration::path(cwd),
    ] {
        if !path.exists() || (options.install.force && path == policy::path(cwd)) {
            crate::commands::links::check_destination(cwd, &path)?;
        }
    }
    let configs = Configs::of(cwd);
    let preset = match options.preset() {
        None if configs.has_provider_default()? => Some(Preset::Mixed),
        selected => selected,
    };
    let (name, wrote_config) = match preset {
        Some(selected) => configs.install(selected)?,
        None => (DEFAULT_NAME, configs.write_default()?),
    };
    let database = database(cwd, options.database_url.as_deref());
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

    let entries = options.install.vendors(preset.and_then(Preset::vendor));
    let installed = install::run(cwd, &options.install, &entries);
    let mapped =
        if entries.contains(&VendorName::Claude) || preset.and_then(Preset::vendor).is_none() {
            crate::commands::codebase::agents_md::write(cwd)
        } else {
            crate::commands::codebase::agents_md::write_agents(cwd)
        };
    let checked = config::check_all(cwd);

    if !inside_git(cwd) {
        let _ = writeln!(
            std::io::stderr(),
            "note: this folder is not in a git repository. The first job will initialize Git here."
        );
    }
    let path = std::path::absolute(configs.path(name)).unwrap_or_else(|_| configs.path(name));
    let connected = database.and_then(connect);
    let ready = connected.is_ok() && installed.is_ok() && mapped.is_ok() && checked.is_ok();
    if ready {
        super::profile::activate(cwd, name)?;
    }
    let said = connected.as_deref().unwrap_or_default();
    let statement = match (preset, name) {
        (None, _) => config_statement(&path, wrote_config),
        (Some(_), _) if !ready => format!(
            "Setup is incomplete. Fix the reported errors and rerun init to select {}.\n",
            path.display()
        ),
        (Some(Preset::CodexAgy), DEFAULT_NAME) => format!(
            "Codex and Antigravity are the default in {}.\n",
            path.display()
        ),
        (Some(selected), DEFAULT_NAME) => format!(
            "Every route in {} uses {}.\n",
            path.display(),
            selected.name()
        ),
        (Some(_), _) => format!(
            "Kept the existing default file. New jobs use {} locally. To select it explicitly, use `super-code start --config {name}`.\n",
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
