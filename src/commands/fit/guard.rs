//! Provides the fixed checks an improved prompt must pass, to support the rule that the
//! improver never changes the person's facts so that a rewrite that drops or invents a
//! path, a command or a number is thrown away and the original is kept.

/// Why the improved prompt is not used, or `None` when it may be.
pub(super) fn fault(original: &str, improved: &str, fixed_texts: &[&str]) -> Option<String> {
    if improved.trim().is_empty() {
        return Some("the rewrite is empty".to_owned());
    }
    let before_tokens = exact_tokens(original);
    let after_tokens = exact_tokens(improved);
    if let Some(lost) = before_tokens
        .iter()
        .find(|token| !after_tokens.contains(token))
    {
        return Some(format!("it drops `{lost}`"));
    }
    // A path, command or number the person never wrote is an invented fact.
    if let Some(added) = after_tokens
        .iter()
        .find(|token| !before_tokens.contains(token))
    {
        return Some(format!("it adds `{added}`"));
    }
    // If a protected instruction was paraphrased we cannot prove that
    // its scope survived. Keep the original in that case.
    let normal = |text: &str| {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let after = normal(improved);
    // An added action can contradict a restriction even when the rewrite
    // quotes that restriction faithfully. Prefer the original if in doubt.
    let before = normal(original);
    for action in [
        "push",
        "publish",
        "deploy",
        "merge",
        "delete",
        "overwrite",
        "approved",
        "authorized",
        "authorised",
        "permitted",
    ] {
        let occurrences = |text: &str| {
            text.split(|c: char| !c.is_alphanumeric())
                .filter(|word| *word == action)
                .count()
        };
        if occurrences(&after) > occurrences(&before) {
            return Some(format!("it adds an action or permission (`{action}`)"));
        }
    }
    for line in original.lines() {
        for sentence in line.split(". ") {
            let part = normal(without_list_marker(sentence));
            let words = format!(
                " {} ",
                part.replace('’', "'")
                    .replace(['.', ',', ':', '!', '?', ';'], " ")
            );
            if [
                " never ",
                " do not ",
                " must not ",
                " don't ",
                " cannot ",
                " read-only ",
                " read only ",
                " no edits ",
                " no changes ",
                " no writes ",
                " no push ",
                " forbidden ",
                " only ",
                " permission ",
                " approval",
                " ask before ",
                " budget",
                " at most ",
                " without ",
            ]
            .iter()
            .any(|phrase| words.contains(phrase))
                && !after.contains(&part)
            {
                return Some("it changes a restriction or permission".to_owned());
            }
        }
    }
    let (before, after) = (word_count(original), word_count(improved));
    if after > 2 * before + 150 {
        return Some(format!("it grows from {before} to {after} words"));
    }
    if let Some(text) = fixed_texts
        .iter()
        .map(|text| first_sentence(text))
        .find(|sentence| improved.contains(sentence))
    {
        return Some(format!("it holds the fixed text \"{text}\""));
    }
    None
}

fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

/// The first sentence of a text: what tells whether the text is in a prompt already.
pub(super) fn first_sentence(text: &str) -> &str {
    match text.find(". ") {
        Some(end) => &text[..=end],
        None => text,
    }
}

/// What must survive a rewrite letter for letter: each span in backticks, and
/// each word that is a URL, a path, a file name or a number.
fn exact_tokens(text: &str) -> Vec<String> {
    let mut tokens: Vec<String> = text
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|span| !span.trim().is_empty() && !span.contains('\n'))
        .map(str::to_owned)
        .collect();
    let words = text
        .lines()
        .map(without_list_marker)
        .flat_map(|line| line.split(|c: char| c.is_whitespace() || c == '`'))
        .map(|word| word.trim_matches(|c: char| "\"'()[]{}<>,;:!?".contains(c)))
        .map(|word| word.trim_end_matches(|c: char| "\"'()[]{}<>,;:!?.".contains(c)))
        .filter(|word| is_exact(word));
    tokens.extend(words.map(str::to_owned));
    tokens.sort();
    tokens.dedup();
    tokens
}

/// A line without the `1.` or `2)` that numbers it in a list: a rewrite may
/// number the person's points without inventing a number.
fn without_list_marker(line: &str) -> &str {
    let trimmed = line.trim_start();
    let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
    let rest = &trimmed[digits..];
    match (digits, rest.strip_prefix(['.', ')'])) {
        (1..=2, Some(after)) if after.starts_with(' ') => after,
        _ => line,
    }
}

fn is_exact(word: &str) -> bool {
    let has_digit = word.chars().any(|c| c.is_ascii_digit());
    // Dates and times count as numbers: 2027-01-15, 09:30.
    let is_number = has_digit
        && word
            .chars()
            .all(|c| c.is_ascii_digit() || ".,%-:$€£".contains(c));
    let is_file_name = word.rsplit_once('.').is_some_and(|(stem, extension)| {
        stem.len() > 1
            && (1..=5).contains(&extension.len())
            && extension.chars().all(|c| c.is_ascii_alphanumeric())
            && extension.chars().any(|c| c.is_ascii_lowercase())
    });
    word.contains("://") || (word.contains('/') && word.len() > 1) || is_number || is_file_name
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kept as a unit test: the guard compares the paths, identifiers, numbers,
    /// dates and commands of two texts, and each case below is one rule of that
    /// comparison that no command-line test reaches without a model call per case.
    #[test]
    fn a_rewrite_passes_only_when_it_keeps_every_name_and_adds_none() {
        let original = "Fix the panic in src/main.rs when `--limit 0` is given; see issue 42.";
        let improved = "Goal: no panic in src/main.rs for `--limit 0` (issue 42). Done when \
                        the command no longer panics.";
        assert_eq!(fault(original, improved, &[]), None, "every name is kept");

        for (before, after) in [
            ("Never push.", "Ask before you push."),
            ("Never push.", "Never push. Now push the change."),
            ("Read-only: review the files.", "Modify the files."),
            ("Don’t edit.", "Edit."),
            ("Review the report.", "The change is approved."),
            ("Spend $5.", "Spend $50."),
            ("Do not change tests.", "Change tests."),
            ("Use at most 50 tokens.", "Use 50 tokens or more."),
            ("Use 1 and 12.", "Use 12."),
            ("Keep x/abc and x/abcd.", "Keep x/abcd."),
        ] {
            assert!(
                fault(before, after, &[]).is_some(),
                "{before} became {after}"
            );
        }
        let original = "Speed up parse.rs by 30 percent.";
        assert_eq!(
            fault(original, "Speed up the parser by 30 percent.", &[]),
            Some("it drops `parse.rs`".to_owned()),
            "a path is dropped"
        );
        assert_eq!(
            fault(original, "Speed up parse.rs a lot.", &[]),
            Some("it drops `30`".to_owned()),
            "a number is dropped"
        );

        let original = "Let list sort by due date.";
        assert_eq!(
            fault(
                original,
                "Sort list by due date; 2027-01-15 comes first.",
                &[]
            ),
            Some("it adds `2027-01-15`".to_owned()),
            "a date is invented"
        );
        assert!(
            fault(
                original,
                "Sort list by due date. Done when `make test` passes.",
                &[]
            )
            .is_some(),
            "a command is invented"
        );

        let original = "Let list sort by due date, and add a way to mark items done.";
        let numbered =
            "Make two changes:\n\n1. Let list sort by due date.\n2) Add a way to mark items done.";
        assert_eq!(
            fault(original, numbered, &[]),
            None,
            "numbering the points invents nothing"
        );

        assert!(
            fault("Tidy it.", &"word ".repeat(200), &[]).is_some(),
            "a rewrite that balloons"
        );
        let fixed = "Check your work one time. Do not start extra rounds.";
        let improved = "Tidy it. Check your work one time. Then stop.";
        assert!(
            fault("Tidy it.", improved, &[fixed]).is_some(),
            "a rewrite that holds a fixed text"
        );
    }
}
