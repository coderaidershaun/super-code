//! Provides `super-code vendors`, what is installed and how each vendor takes a
//! model and an effort, to support discovery so that an agent makes a correct first call.

use std::path::Path;
use std::thread;
use std::time::Duration;

use super::config::{configs_of, purpose_line};
use crate::commands::fields::{field, optional_field};
use crate::commands::stdout::print_to_stdout;
use crate::error::Error;
use crate::vendors::probe::{find_on_path, output_within, version_in};
use crate::vendors::{Effort, VendorName};

/// List the vendor CLIs `super-code run` can drive, or describe one with its models.
#[derive(clap::Args)]
#[command(
    after_help = "With no vendor: one line per vendor (installed, version, and \
                        proof: `real-run` when real runs proved it, `documentation` when it \
                        was built from the vendor's documentation alone), then the effort \
                        words, the purposes of the default config and the form of a run.\n\
                        With a vendor: how it takes a model and an effort, an example, and \
                        its models. Listing models may call the vendor's CLI."
)]
pub struct VendorsOptions {
    /// Describe this vendor and list its models
    #[arg(value_enum)]
    vendor: Option<VendorName>,
}

const VERSION_LIMIT: Duration = Duration::from_secs(10);

/// # Errors
/// [`Error::Config`] when the default config cannot be read, and [`Error::Stdout`].
pub fn run(cwd: &Path, options: &VendorsOptions) -> Result<(), Error> {
    let text = match options.vendor {
        Some(name) => description(name),
        None => overview(&default_purposes(cwd)?),
    };
    print_to_stdout(&text)
}

/// The purposes of the default config, one line each: what a caller may pass
/// as `--purpose` and which agent it gets.
fn default_purposes(cwd: &Path) -> Result<String, Error> {
    let agents = configs_of(cwd)?.load(&super::profile::inherited(cwd, None)?)?;
    let lines = agents
        .iter()
        .map(|(purpose, agent)| purpose_line(purpose, agent) + "\n");
    Ok(lines.collect())
}

fn overview(purposes: &str) -> String {
    // Each CLI takes a moment to print its version, so they are asked at once.
    let lines: Vec<String> = thread::scope(|scope| {
        let probes: Vec<_> = VendorName::ALL
            .into_iter()
            .map(|name| scope.spawn(move || status_line(name)))
            .collect();
        let lines = probes.into_iter().map(|probe| {
            probe
                .join()
                .expect("a version probe returns a line and never panics")
        });
        lines.collect()
    });
    format!(
        "{}\nefforts={}\n{}run: super-code run --purpose <purpose> [--label \"<few words>\"] \
         \"<prompt>\"\nmodels: super-code vendors <vendor>\n",
        lines.join("\n"),
        Effort::list(&Effort::ALL).replace(' ', ""),
        purposes,
    )
}

fn status_line(name: VendorName) -> String {
    let facts = name.vendor().facts();
    let is_installed = find_on_path(facts.binary).is_some();
    let version = is_installed
        .then(|| output_within(facts.binary, &["--version"], VERSION_LIMIT))
        .flatten()
        .and_then(|output| version_in(&output));
    [
        field("vendor", name.as_str()),
        field("installed", if is_installed { "yes" } else { "no" }),
        optional_field("version", version.as_ref()),
        field("binary", facts.binary),
        field("proof", facts.proof),
        field("title", facts.title),
    ]
    .join(" ")
}

fn description(name: VendorName) -> String {
    let vendor = name.vendor();
    let facts = vendor.facts();
    format!(
        "{}\neffort: {}\nmodel: {}\nexample config entry: {{ vendor: {}, model: {}, effort: {}, \
         skills: [] }}\nmodels:\n{}\n",
        status_line(name),
        facts.effort,
        facts.models,
        name.as_str(),
        facts.example_model,
        facts.example_effort.as_str(),
        vendor.models().join("\n"),
    )
}
