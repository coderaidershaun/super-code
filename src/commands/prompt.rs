//! Provides `super-code prompt`, one prompt fitted to the model that will receive it,
//! to support callers that write prompts for other agents so that a vague prompt is
//! improved for its reader and a clear one is returned unchanged.

use std::io::Write;
use std::path::{Path, PathBuf};

use super::config::configs_of;
use super::fit::{self, Calls};
use super::run::prompt::read_prompt;
use super::stdout::print_line_to_stdout;
use super::store_options::StoreOptions;
use crate::config::DEFAULT_NAME;
use crate::config::prompt::Receiver;
use crate::error::Error;
use crate::vendors::{Effort, VendorName};

/// Fit a prompt to the vendor, model and effort that will receive it: system-1 checks it against the notes of config-prompt.yaml, and on yes prompt-improve rewrites it.
#[derive(clap::Args)]
#[command(after_help = "\
The notes for the vendor, model and effort come from .super-code/config-prompt.yaml, which is
written when missing and never overwritten. The system-1 model of the config names the checks
of the notes that the prompt fails; super-code improves the prompt only when one of them is
major. The agent of purpose prompt-improve then rewrites it, and super-code keeps the original
when the rewrite drops a path, name or number, grows too long, or holds a fixed text.

stdout is the prompt to send and nothing else: the improved prompt, or the prompt unchanged.
stderr has one note that says which, with the runs that checked and rewrote it, and one line
for each piece of advice. A vendor with no notes, or a check that fails, returns the prompt
unchanged and says why on stderr.")]
pub struct PromptOptions {
    /// The vendor of the agent that will receive the prompt
    #[arg(long, value_enum, required_unless_present = "purpose")]
    vendor: Option<VendorName>,

    /// Its model, in the vendor's own naming [default: the vendor's notes only]
    #[arg(long, conflicts_with = "purpose")]
    model: Option<String>,

    /// Its effort [default: no effort's notes]
    #[arg(long, value_enum, conflicts_with = "purpose")]
    effort: Option<Effort>,

    /// Take vendor, model and effort from this purpose of the config instead
    #[arg(long, conflicts_with = "vendor")]
    purpose: Option<String>,

    /// A person answers the receiving agent's questions
    #[arg(long)]
    attended: bool,

    /// The config to read system-1, prompt-improve and --purpose from [default: default]
    #[arg(long, value_name = "NAME")]
    config: Option<String>,

    /// Read the prompt from this file
    #[arg(long, value_name = "FILE", conflicts_with = "prompt")]
    prompt_file: Option<PathBuf>,

    #[command(flatten)]
    store: StoreOptions,

    /// The prompt; with `-` or none it is read from stdin
    prompt: Option<String>,
}

/// # Errors
/// The errors of reading the prompt, of the store, and of resolving --purpose.
pub fn run(cwd: &Path, options: PromptOptions) -> Result<(), Error> {
    let prompt = read_prompt(options.prompt.as_deref(), options.prompt_file.as_deref())?;
    let store = options.store.open(cwd)?;
    // The fitting below never fails, so a halt must be met here, not in it.
    crate::halt::refuse_if_open(&store)?;
    let config = options.config.as_deref().unwrap_or(DEFAULT_NAME);
    let receiver = match (&options.purpose, options.vendor) {
        (Some(purpose), _) => {
            let agent = configs_of(cwd)?.resolve(config, purpose)?.agent;
            Receiver {
                vendor: agent.vendor,
                model: Some(agent.model),
                effort: Some(agent.effort),
                attended: options.attended,
            }
        }
        (None, Some(vendor)) => Receiver {
            vendor,
            model: options.model.clone(),
            effort: options.effort,
            attended: options.attended,
        },
        (None, None) => unreachable!("clap requires --vendor unless --purpose is given"),
    };
    let calls = Calls {
        cwd,
        store: &store,
        config,
        job: None,
        step: super::decision::step::FIT_PROMPT,
        subject: "the prompt",
    };
    let fitted = fit::improve(&calls, &receiver, prompt.trim_end());
    let mut stderr = std::io::stderr();
    // The note repeats what the run records hold; a closed stderr loses nothing.
    let _ = writeln!(stderr, "note: {}", fitted.note);
    for advice in &fitted.advice {
        let _ = writeln!(stderr, "advice: {advice}");
    }
    print_line_to_stdout(&fitted.prompt)
}
