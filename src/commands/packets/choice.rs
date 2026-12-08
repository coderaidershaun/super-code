//! Provides the end of the screen of `packets ready`: the config file it names, and
//! either the start of the build or the choice the person makes, to support a build
//! that starts without a yes, or on one keystroke where the table asks for one.

use std::fs;
use std::path::Path;

use super::JobPlace;
use crate::config::{Configs, DEFAULT_NAME, is_default_text};
use crate::error::Error;

/// The label of the option that starts the build; `confirm --said` takes only it.
pub(super) const BUILD: &str = "Build it";

/// The options of the confirmation, recommended first: the label, what choosing
/// it does, and what `confirm` tells the lead when it is given as the person's yes.
const OPTIONS: [(&str, &str, &str); 4] = [
    (
        BUILD,
        "start the orchestrators above, with these models",
        "",
    ),
    (
        "Change something",
        "say what, and the lead changes the packets and shows this screen again",
        "the person chose to change something: ask what, change the packets, then run \
         `super-code packets ready` and ask again",
    ),
    (
        "Check the models first",
        "edit the config file named above, then the lead shows this screen again",
        "the person chose to check the models first: wait until they have edited the config \
         file the screen names, then run `super-code packets ready` and ask again",
    ),
    (
        "Stop",
        "start nothing; the job folder is kept",
        "the person chose to stop: start nothing",
    ),
];

/// The file in a job folder that says `super-code start` wrote the default
/// config, because the project had none when the job began.
pub(in crate::commands) const CONFIG_CREATED_FILE: &str = "config-created.txt";

/// Notes in the job folder that `super-code start` wrote the default config.
///
/// # Errors
/// [`Error::Io`] when the note cannot be written.
pub(in crate::commands) fn note_config_created(job: &Path, config: &Path) -> Result<(), Error> {
    let path = job.join(CONFIG_CREATED_FILE);
    fs::write(&path, format!("{}\n", config.display())).map_err(|source| Error::Io { path, source })
}

/// Where the default config came from, in plain words; `it` names the file.
fn origin(place: &JobPlace, path: &Path, written_now: bool, it: &str) -> String {
    let created = |when: &str| {
        format!(
            "super-code created {it} {when}, because there was none, with super-code's default models."
        )
    };
    if written_now {
        return created("just now");
    }
    if place.dir.join(CONFIG_CREATED_FILE).is_file() {
        return created("when this job started");
    }
    let mut there = format!("{it} was there before this job began");
    there[..1].make_ascii_uppercase();
    match fs::read_to_string(path).is_ok_and(|text| is_default_text(&text)) {
        true => {
            format!("{there}, and still holds super-code's default models.")
        }
        false => format!("{there}."),
    }
}

/// The lines that name the config in use and ask the person to check it.
/// `written_now` is whether this command wrote the default config; `asked`,
/// whether the person approves the build after reading them.
pub(super) fn config_lines(
    place: &JobPlace,
    config: &str,
    written_now: bool,
    asked: bool,
) -> Vec<String> {
    let configs = Configs::of(&place.project);
    let default = configs.path(DEFAULT_NAME);
    let (files, it) = match config == DEFAULT_NAME {
        true => (format!("Config file: {}", default.display()), "it"),
        false => (
            format!(
                "Config files: {}, and {} for the purposes it leaves out",
                configs.path(config).display(),
                default.display()
            ),
            "the default config",
        ),
    };
    let (head, check) = match asked {
        true => (
            "Before you build, check the models.",
            "Check that you are happy with the vendor, model and effort it gives each role above.",
        ),
        false => (
            "Check the models.",
            "Check the vendor, model and effort it gives each role above; if one is wrong, stop \
             the build and edit the file.",
        ),
    };
    vec![
        head.to_owned(),
        format!("   {files}"),
        format!("   {}", origin(place, &default, written_now, it)),
        format!("   {check}"),
    ]
}

/// The end of a screen when no one approves the build: it starts now, how to
/// watch it and stop it, then the line that starts it.
pub(super) fn start_lines(job: &str, short_hash: &str) -> Vec<String> {
    vec![
        "The build starts now; no approval is asked (confirm: none in config-orchestration.yaml)."
            .to_owned(),
        "   Watch it: super-code watch".to_owned(),
        format!("   Stop it: super-code packets stop {job}"),
        format!("To start: super-code packets start {job}   # hash {short_hash}"),
    ]
}

/// The choice the screen ends with, then the line that confirms it.
pub(super) fn choice_lines(job: &str, short_hash: &str) -> Vec<String> {
    let mut lines = vec!["Choose one; the first is recommended:".to_owned()];
    for (number, (label, does, _)) in OPTIONS.iter().enumerate() {
        lines.push(format!("   {}. {label}: {does}", number + 1));
    }
    lines.push(format!(
        "To confirm: super-code packets confirm {job} --said \"{BUILD}\" --hash {short_hash}"
    ));
    lines
}

/// An option's label as the lead may pass it: any case, with or without the
/// harness's "(Recommended)" mark, quotes or end punctuation.
fn plain(said: &str) -> String {
    let lower = said.to_lowercase().replace("(recommended)", " ");
    let words: Vec<&str> = lower.split_whitespace().collect();
    words
        .join(" ")
        .trim_matches(|c: char| c.is_ascii_punctuation())
        .trim()
        .to_owned()
}

/// `Ok` when `said` is the build option; else why `confirm` refuses it.
///
/// # Errors
/// The reason, for the lead, when `said` is another option or no option.
pub(super) fn check_said(said: &str) -> Result<(), String> {
    let given = plain(said);
    match OPTIONS.iter().find(|(label, _, _)| plain(label) == given) {
        Some((BUILD, _, _)) => Ok(()),
        Some((_, _, refusal)) => Err(format!("{refusal}; only \"{BUILD}\" confirms")),
        None => Err(format!(
            "--said is the label of the option the person chose, and only \"{BUILD}\" \
             confirms; ask the person with the choice the screen ends with"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_build_option_confirms_in_any_case_and_with_its_mark() {
        assert!(check_said("Build it").is_ok());
        assert!(check_said("  build IT (Recommended) ").is_ok());
        assert!(check_said("\"Build it.\"").is_ok());
        assert!(check_said("Stop").unwrap_err().contains("chose to stop"));
        assert!(
            check_said("Check the models first")
                .unwrap_err()
                .contains("edited the config")
        );
        assert!(check_said("yes").unwrap_err().contains("only \"Build it\""));
        assert!(check_said("Build it now").is_err());
        assert!(check_said("").is_err());
    }
}
