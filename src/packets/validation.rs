//! Provides the validation file of a packet and the rules it must meet, to support
//! checks a reader who did not do the work can confirm so that a vague or
//! unfalsifiable check is refused before any agent starts.

use serde::Deserialize;

/// What correct output of one orchestrator's job looks like.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Validation {
    pub version: u32,
    pub good: String,
    #[serde(default)]
    pub out_of_scope: Vec<String>,
    pub must: Vec<Check>,
    #[serde(default)]
    pub negotiable: Vec<Check>,
}

/// One fact about the result, with how it is shown.
#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub check: String,
    pub run: Option<String>,
    pub expect: Option<Expect>,
    pub timeout_s: Option<u64>,
    pub observe: Option<String>,
    pub waive_only_if: Option<String>,
}

/// What a command check must show.
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    pub exit: Option<i32>,
    #[serde(default)]
    pub output_has: Vec<String>,
    #[serde(default)]
    pub output_lacks: Vec<String>,
}

/// The two levels of a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Must,
    Negotiable,
}

impl Level {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Must => "must",
            Level::Negotiable => "negotiable",
        }
    }
}

/// How long a command check may run when its file does not say.
pub const DEFAULT_TIMEOUT_S: u64 = 600;
const MAX_TIMEOUT_S: u64 = 3600;
const MAX_MUSTS: usize = 12;
const MAX_NEGOTIABLES: usize = 8;
const MAX_CHECK_WORDS: usize = 30;
const MAX_OBSERVE_WORDS: usize = 40;
const MAX_GOOD_WORDS: usize = 80;

/// A check that begins with one of these describes a step, not an end state.
const DOING_VERBS: [&str; 17] = [
    "add",
    "implement",
    "create",
    "write",
    "refactor",
    "update",
    "make",
    "ensure",
    "fix",
    "improve",
    "handle",
    "support",
    "change",
    "use",
    "test",
    "verify",
    "check",
];

/// Words of judgement that no reader can confirm without a command.
const JUDGEMENT_WORDS: [&str; 18] = [
    "clean",
    "cleaner",
    "good",
    "well",
    "properly",
    "correct",
    "correctly",
    "appropriate",
    "robust",
    "nice",
    "better",
    "reasonable",
    "readable",
    "clear",
    "idiomatic",
    "maintainable",
    "works",
    "as expected",
];

/// A command that always exits 0 proves nothing.
const ALWAYS_TRUE: [&str; 3] = ["true", ":", "exit 0"];
const MASKED_ENDINGS: [&str; 3] = ["|| true", "|| :", "; true"];

impl Validation {
    /// Every check with its level, musts first.
    pub fn checks(&self) -> impl Iterator<Item = (Level, &Check)> {
        let musts = self.must.iter().map(|check| (Level::Must, check));
        musts.chain(
            self.negotiable
                .iter()
                .map(|check| (Level::Negotiable, check)),
        )
    }

    #[must_use]
    pub fn find(&self, id: &str) -> Option<(Level, &Check)> {
        self.checks().find(|(_, check)| check.id == id)
    }

    /// Every rule the file breaks, as `<id>: <fault>` or `<fault>`.
    #[must_use]
    pub fn faults(&self) -> Vec<String> {
        let mut faults = Vec::new();
        if self.version != 1 {
            faults.push("version must be 1".to_owned());
        }
        let good_words = words(&self.good);
        if good_words == 0 || good_words > MAX_GOOD_WORDS {
            faults.push(format!(
                "good must be 1 to 3 sentences of at most {MAX_GOOD_WORDS} words; it has {good_words} words"
            ));
        }
        if self.must.is_empty() || self.must.len() > MAX_MUSTS {
            faults.push(format!(
                "there must be 1 to {MAX_MUSTS} musts; there are {}",
                self.must.len()
            ));
        }
        if self.negotiable.len() > MAX_NEGOTIABLES {
            faults.push(format!(
                "there may be at most {MAX_NEGOTIABLES} negotiables; there are {}",
                self.negotiable.len()
            ));
        }
        if !self.must.is_empty() && self.must.iter().all(|check| check.run.is_none()) {
            faults.push(
                "at least one must needs `run`: a command that no agent's word decides".to_owned(),
            );
        }
        let mut seen: Vec<&str> = Vec::new();
        for (level, check) in self.checks() {
            if seen.contains(&check.id.as_str()) {
                faults.push(format!("{}: the id is used twice", check.id));
            }
            seen.push(&check.id);
            faults.extend(
                check_faults(level, check)
                    .into_iter()
                    .map(|fault| format!("{}: {fault}", check.id)),
            );
        }
        faults
    }
}

fn check_faults(level: Level, check: &Check) -> Vec<String> {
    let mut faults = Vec::new();
    let prefix = match level {
        Level::Must => 'M',
        Level::Negotiable => 'N',
    };
    let number = check.id.strip_prefix(prefix);
    if !number.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
        faults.push(format!(
            "a {} id is {prefix}1, {prefix}2 and so on",
            level.as_str()
        ));
    }
    let sentence = check.check.trim();
    let count = words(sentence);
    if sentence.contains('\n') || count == 0 || count > MAX_CHECK_WORDS || !sentence.ends_with('.')
    {
        faults.push(format!(
            "check must be one sentence on one line, at most {MAX_CHECK_WORDS} words, ending in a full stop"
        ));
    }
    let first = sentence
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    if DOING_VERBS.contains(&first.as_str()) {
        faults.push(format!(
            "check begins with `{first}`, a step; write the end state that is true when the work is right"
        ));
    }
    match (&check.run, &check.observe) {
        (Some(_), Some(_)) | (None, None) => {
            faults.push("a check has exactly one of `run` and `observe`".to_owned());
        }
        (Some(run), None) => faults.extend(run_faults(run, check.timeout_s)),
        (None, Some(observe)) => {
            if check.expect.is_some() || check.timeout_s.is_some() {
                faults.push("`expect` and `timeout_s` go only with `run`".to_owned());
            }
            if !has_anchor(observe) {
                faults.push(
                    "observe names no place to look: give a file path or a `backticked` token"
                        .to_owned(),
                );
            }
            if words(observe) > MAX_OBSERVE_WORDS {
                faults.push(format!("observe has more than {MAX_OBSERVE_WORDS} words"));
            }
            if let Some(word) = judgement_word(sentence) {
                faults.push(format!(
                    "check uses `{word}`, a judgement no reader can confirm; give a command or a fact"
                ));
            }
        }
    }
    if level == Level::Must && check.waive_only_if.is_some() {
        faults.push("a must cannot be waived: `waive_only_if` is for negotiables".to_owned());
    }
    faults
}

fn run_faults(run: &str, timeout: Option<u64>) -> Vec<String> {
    let mut faults = Vec::new();
    let command = run.trim();
    let masked = MASKED_ENDINGS
        .iter()
        .any(|ending| command.ends_with(ending));
    if command.is_empty() || ALWAYS_TRUE.contains(&command) || masked {
        faults.push("run cannot fail, so it proves nothing".to_owned());
    }
    if command.contains("validation.yaml") {
        faults.push("run must check the work, not the validation file".to_owned());
    }
    if timeout.is_some_and(|seconds| seconds == 0 || seconds > MAX_TIMEOUT_S) {
        faults.push(format!("timeout_s is 1 to {MAX_TIMEOUT_S}"));
    }
    faults
}

fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

fn judgement_word(sentence: &str) -> Option<&'static str> {
    let lower = sentence.to_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .collect();
    JUDGEMENT_WORDS
        .into_iter()
        .find(|word| match word.contains(' ') {
            true => lower.contains(word),
            false => tokens.contains(word),
        })
}

/// True when `text` names a place: a `backticked` token, or a path (a token
/// with `/` or a file extension).
#[must_use]
pub fn has_anchor(text: &str) -> bool {
    let backticked = text
        .split('`')
        .skip(1)
        .step_by(2)
        .any(|inside| !inside.trim().is_empty());
    backticked || !paths_in(text).is_empty()
}

/// The tokens of `text` that look like file paths, with any `:line` taken off.
#[must_use]
pub fn paths_in(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || c == '`' || c == '"' || c == '\'' || c == ',')
        .map(|token| token.trim_matches(|c: char| matches!(c, '(' | ')' | ';' | '.' | ':')))
        .map(|token| token.split(':').next().unwrap_or_default())
        .filter(|token| !token.starts_with('-') && !token.contains("://"))
        .filter(|token| is_path_like(token))
        .map(str::to_owned)
        .collect()
}

fn is_path_like(token: &str) -> bool {
    if token.len() < 3 {
        return false;
    }
    let has_extension = token.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty()
            && (1..=5).contains(&extension.len())
            && extension.chars().all(|c| c.is_ascii_alphanumeric())
            && extension.chars().any(|c| c.is_ascii_alphabetic())
    });
    let has_folder = token.contains('/') && token.chars().any(char::is_alphanumeric);
    has_extension || has_folder
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(yaml: &str) -> Validation {
        serde_yaml_ng::from_str(yaml).expect("valid yaml")
    }

    const GOOD: &str = "\
version: 1
good: A script gets JSON.
must:
  - id: M1
    check: \"`report --json` prints valid JSON.\"
    run: report --json | jq -e .
negotiable:
  - id: N1
    check: The README shows one example.
    observe: \"`README.md` has a code block with `report --json`.\"
";

    #[test]
    fn a_good_file_has_no_fault() {
        assert_eq!(parsed(GOOD).faults(), Vec::<String>::new());
    }

    #[test]
    fn each_rule_names_its_fault() {
        let bad = parsed(
            "\
version: 2
good: \"\"
must:
  - id: M1
    check: Add JSON support
    observe: Read the section.
    waive_only_if: never
  - id: X2
    check: The code is clean.
    observe: The code in `src/` reads well.
  - id: M1
    check: It runs.
    run: cargo test || true
    timeout_s: 0
",
        );

        let faults = bad.faults();

        let expected = [
            "version must be 1",
            "good must be 1 to 3 sentences of at most 80 words; it has 0 words",
            "M1: check must be one sentence on one line",
            "M1: check begins with `add`, a step",
            "M1: observe names no place to look",
            "M1: a must cannot be waived",
            "X2: a must id is M1, M2 and so on",
            "X2: check uses `clean`, a judgement",
            "M1: the id is used twice",
            "M1: run cannot fail",
            "M1: timeout_s is 1 to 3600",
        ];
        for fault in expected {
            assert!(
                faults.iter().any(|found| found.starts_with(fault)),
                "missing `{fault}` in {faults:#?}"
            );
        }
    }

    #[test]
    fn a_file_whose_musts_are_all_observed_is_refused() {
        let observed = GOOD.replace(
            "run: report --json | jq -e .",
            "observe: \"`report --json` prints a brace.\"",
        );
        let faults = parsed(&observed).faults();
        assert!(
            faults[0].starts_with("at least one must needs `run`"),
            "{faults:?}"
        );
    }

    #[test]
    fn a_judgement_word_is_allowed_when_a_command_decides() {
        let file = parsed(&GOOD.replace("prints valid JSON", "works with good JSON"));
        assert_eq!(file.faults(), Vec::<String>::new());
    }

    #[test]
    fn paths_are_found_with_lines_and_punctuation_taken_off() {
        assert_eq!(
            paths_in("README.md:88 has it; see (src/run/mod.rs). and/or 1.5 `--json`"),
            vec!["README.md", "src/run/mod.rs", "and/or"]
        );
    }
}
