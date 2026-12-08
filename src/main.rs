//! The `super-code` binary: reads the command line and hands each command to
//! its handler in the library.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use super_code::commands::{
    check, codebase, config, decision, follow, halt, init, install, orchestrators, packets, prompt,
    run, runs, show, start, tree, vendors, watch,
};
use super_code::error::{Error, HALT_EXIT};

#[derive(Parser)]
#[command(
    name = "super-code",
    version,
    about = "Tools for an agent: map a codebase, and run any vendor's coding agent the same way"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

// Each command's description is the doc comment of its options struct, which
// clap reads when the variant has none.
#[derive(Subcommand)]
enum Command {
    Codebase(codebase::CodebaseOptions),
    Smells(codebase::SmellsOptions),
    Run(Box<run::RunOptions>),
    Runs(runs::RunsOptions),
    Show(show::ShowOptions),
    Follow(follow::FollowOptions),
    Vendors(vendors::VendorsOptions),
    Watch(watch::WatchOptions),
    Config(config::ConfigOptions),
    Decision(decision::DecisionOptions),
    Start(start::StartOptions),
    Prompt(prompt::PromptOptions),
    Orchestrators(orchestrators::OrchestratorsOptions),
    Init(init::InitOptions),
    Install(install::InstallOptions),
    Halt(halt::HaltOptions),
    Packets(packets::PacketsOptions),
    Check(check::CheckOptions),
    Tree(tree::TreeOptions),
    Clean(packets::clean::CleanOptions),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let here = PathBuf::from(".");
    // Every command but the outline of the folder works from the project.
    let root = super_code::config::root::project_root(&here);
    // Where the root is the folder itself, `.` keeps the paths it prints short.
    let cwd = match std::fs::canonicalize(&here).is_ok_and(|at| at == root) {
        true => here.clone(),
        false => root,
    };

    match cli.command {
        Command::Codebase(options) => finish(codebase::run(&here, options)),
        Command::Smells(options) => finish(codebase::smells(&here, options)),
        Command::Run(options) => finish(run::run(&cwd, *options)),
        Command::Runs(options) => finish(runs::run(&cwd, &options)),
        Command::Show(options) => finish(show::run(&cwd, &options)),
        Command::Follow(options) => finish(follow::run(&cwd, &options)),
        Command::Vendors(options) => finish(vendors::run(&cwd, &options)),
        Command::Watch(options) => finish(watch::run(&cwd, &options)),
        Command::Config(options) => finish(config::run(&cwd, &options)),
        Command::Decision(options) => finish(decision::run(&cwd, options)),
        Command::Start(options) => finish(start::run(&cwd, options)),
        Command::Prompt(options) => finish(prompt::run(&cwd, options)),
        Command::Orchestrators(options) => finish(orchestrators::run(&cwd, &options)),
        Command::Init(options) => finish(init::run(&cwd, &options)),
        Command::Install(options) => finish(install::run(&cwd, &options)),
        Command::Halt(options) => finish(halt::run(&cwd, &options)),
        Command::Packets(options) => finish(packets::run(&cwd, &options)),
        Command::Check(options) => finish(check::run(&cwd, &options)),
        Command::Tree(options) => finish(tree::run(&cwd, &options)),
        Command::Clean(options) => finish(packets::clean::run(&cwd, &options)),
    }
}

/// A failure writes exactly one line on stderr, `error: ` and the error, and
/// exits 1; a halt writes its fixed line and exits 3. Clap exits 2 itself
/// when the command line is wrong.
fn finish(result: Result<(), Error>) -> ExitCode {
    let Err(error) = result else {
        return ExitCode::SUCCESS;
    };
    if let Error::Halted { code, message } = &error {
        let line = format!("super-code HALT: {code}: {message}").replace(['\r', '\n'], " ");
        let _ = writeln!(std::io::stderr(), "{line}");
        return ExitCode::from(HALT_EXIT);
    }
    // If stderr cannot be written to, there is nowhere left to report it.
    let _ = writeln!(std::io::stderr(), "{}", error_line(error));
    ExitCode::FAILURE
}

/// The error and each of its sources, joined by `: `, as one line. Agents read
/// stderr line by line, so a line end in a tool's output must not split it.
fn error_line(error: Error) -> String {
    let text = format!("error: {:#}", anyhow::Error::new(error));
    text.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_text_with_line_ends_prints_as_one_line() {
        let error = Error::Io {
            path: PathBuf::from("a\nb"),
            source: std::io::Error::other("first line\nsecond line\r\nthird line"),
        };

        let line = error_line(error);

        assert!(line.starts_with("error: "));
        assert!(!line.contains('\n'));
        assert!(!line.contains('\r'));
    }
}
