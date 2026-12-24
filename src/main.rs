//! Provides the `super-code` command line, to support a single entry point
//! so that every command reports errors and exit codes consistently.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use super_code::commands::{
    check, codebase, config, decision, halt, init, master, messages, orchestrators, packets,
    recovery, run, show, start, tree, vendors, watch,
};
use super_code::error::{Error, HALT_EXIT};

#[derive(Parser)]
#[command(
    name = "super-code",
    version,
    about = "Run coding agents on a request, check their work and record every call; and map a codebase"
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
    Show(show::ShowOptions),
    Sessions(messages::SessionsOptions),
    Pause(recovery::PauseOptions),
    Downtime(recovery::DowntimeOptions),
    Message(messages::MessageOptions),
    Reply(messages::ReplyOptions),
    Inbox(messages::InboxOptions),
    Vendors(vendors::VendorsOptions),
    Watch(watch::WatchOptions),
    Config(config::ConfigOptions),
    Decision(decision::DecisionOptions),
    Start(start::StartOptions),
    Master(master::MasterOptions),
    Resume(master::ResumeOptions),
    Orchestrators(orchestrators::OrchestratorsOptions),
    Init(init::InitOptions),
    Halt(halt::HaltOptions),
    Packets(packets::PacketsOptions),
    Check(check::CheckOptions),
    Tree(tree::TreeOptions),
    Clean(packets::clean::CleanOptions),
}

fn main() -> ExitCode {
    if let Some(status) = run::vendor_entry() {
        return status;
    }
    if let Some(status) = super_code::packets::runner::validation_entry() {
        return status;
    }
    let cli = Cli::parse();
    if std::env::var_os(run::REVIEW_VARIABLE).is_some() && !matches!(cli.command, Command::Pause(_))
    {
        return finish(Err(Error::CheckRefused {
            reason: "a validation reviewer can only return its verdict or pause itself".into(),
        }));
    }
    if std::env::var_os(run::HELPER_VARIABLE).is_some()
        && !matches!(
            cli.command,
            Command::Codebase(_)
                | Command::Smells(_)
                | Command::Show(_)
                | Command::Sessions(_)
                | Command::Pause(_)
                | Command::Downtime(_)
                | Command::Message(_)
                | Command::Reply(_)
                | Command::Inbox(_)
                | Command::Watch(_)
                | Command::Vendors(_)
        )
    {
        return finish(Err(Error::CheckRefused {
            reason: "a direct helper can inspect work, exchange messages and pause itself. Return decisions and delegation to the caller".into(),
        }));
    }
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
        Command::Run(options) => {
            let checkpoint = options.is_checkpoint();
            let result = run::run(&cwd, *options);
            let deferred = checkpoint && matches!(result, Err(Error::MasterLimit { .. }));
            let status = finish(result);
            if deferred {
                ExitCode::from(run::DEFERRED_EXIT)
            } else {
                status
            }
        }
        Command::Show(options) => finish(show::run(&cwd, &options)),
        Command::Sessions(options) => finish(messages::sessions(&cwd, &options)),
        Command::Pause(options) => finish(recovery::pause(&cwd, &options)),
        Command::Downtime(options) => finish(recovery::downtime(&cwd, &options)),
        Command::Message(options) => finish(messages::send(&cwd, &options)),
        Command::Reply(options) => finish(messages::reply(&cwd, &options)),
        Command::Inbox(options) => finish(messages::inbox(&cwd, &options)),
        Command::Vendors(options) => finish(vendors::run(&cwd, &options)),
        Command::Watch(options) => finish(watch::run(&cwd, &options)),
        Command::Config(options) => finish(config::run(&cwd, &options)),
        Command::Decision(options) => finish(decision::run(&cwd, options)),
        Command::Start(options) => finish(start::run(&cwd, options)),
        Command::Master(options) => finish(master::run(&cwd, &options)),
        Command::Resume(options) => finish(master::resume(&cwd, &options)),
        Command::Orchestrators(options) => finish(orchestrators::run(&cwd, &options)),
        Command::Init(options) => finish(init::run(&cwd, &options)),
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
    let halt = match &error {
        Error::Halted { code, message } => Some((code.as_str(), message.clone())),
        Error::StoreUnreachable { .. } => Some(("store-unreachable", error.to_string())),
        _ => None,
    };
    if let Some((code, message)) = halt {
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
