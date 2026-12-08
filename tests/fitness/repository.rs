//! Provides the rules every file of the repository keeps — the opening comment, the
//! length limit, the one way git is started, where a unit test may live, and nothing
//! private in a public repository — to support a codebase any agent can change so
//! that a file that breaks a rule is named here with the rule it breaks.

use std::fs;
use std::path::{Path, PathBuf};

use crate::support::GIT_REPOSITORY_VARIABLES;

/// The root of the repository.
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Every file of the repository that git would hold: tracked or new, not ignored.
fn files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = ignore::WalkBuilder::new(root())
        .hidden(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(|entry| {
            entry
                .path()
                .strip_prefix(root())
                .expect("under the root")
                .to_path_buf()
        })
        .collect();
    files.sort();
    files
}

/// The Rust files of `src` and `tests`, fixtures left out, with their text.
fn rust_files() -> Vec<(PathBuf, String)> {
    files()
        .into_iter()
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .filter(|path| !path.starts_with("tests/fixtures"))
        .map(|path| {
            let text = fs::read_to_string(root().join(&path)).expect("a Rust file reads");
            (path, text)
        })
        .collect()
}

/// The opening `//!` comment of `text`, as one line.
fn opening_comment(text: &str) -> String {
    text.lines()
        .take_while(|line| line.starts_with("//!"))
        .map(|line| line.trim_start_matches("//!").trim())
        .collect::<Vec<&str>>()
        .join(" ")
}

#[test]
fn every_rust_file_says_what_it_provides_and_why_and_stays_under_500_lines() {
    let mut broken = Vec::new();
    for (path, text) in rust_files() {
        let comment = opening_comment(&text);
        let paragraph = comment.split("  ").next().unwrap_or_default();
        if !(paragraph.starts_with("Provides ")
            && paragraph.contains(" to support ")
            && paragraph.contains(" so that "))
        {
            broken.push(format!(
                "{}: its opening comment is not `Provides …, to support … so that …`",
                path.display()
            ));
        }
        let lines = text.lines().count();
        if lines > 500 {
            broken.push(format!(
                "{}: {lines} lines, over the limit of 500",
                path.display()
            ));
        }
    }
    assert!(
        broken.is_empty(),
        "the form of each file:\n{}",
        broken.join("\n")
    );
}

#[test]
fn git_is_started_only_through_the_two_helpers_that_drop_a_hooks_repository() {
    // Each place that may start git: the product's helper and the tests' own.
    let allowed = [
        Path::new("src/packets/git.rs"),
        Path::new("tests/support/mod.rs"),
    ];
    let start = concat!("Command::new(\"", "git\")");
    let mut starts = Vec::new();
    for (path, text) in rust_files() {
        for (number, line) in text.lines().enumerate() {
            if line.contains(start) {
                starts.push((path.clone(), number + 1));
            }
        }
    }
    let stray: Vec<String> = starts
        .iter()
        .filter(|(path, _)| !allowed.contains(&path.as_path()))
        .map(|(path, line)| format!("{}:{line}", path.display()))
        .collect();
    assert!(
        stray.is_empty(),
        "git started outside `git_in` and `test_git`: {}",
        stray.join(", ")
    );
    assert_eq!(starts.len(), 2, "each helper starts git once: {starts:?}");
    assert_eq!(
        super_code::packets::git::REPOSITORY_VARIABLES,
        GIT_REPOSITORY_VARIABLES,
        "the tests drop the same variables as the product"
    );
}

#[test]
fn a_unit_test_lives_beside_its_code_only_with_the_reason_no_outer_test_can_hold_it() {
    let mut unreasoned = Vec::new();
    let mut kept = 0;
    for (path, text) in rust_files()
        .into_iter()
        .filter(|(path, _)| path.starts_with("src"))
    {
        let lines: Vec<&str> = text.lines().collect();
        for (at, line) in lines.iter().enumerate() {
            if line.trim() != "#[test]" {
                continue;
            }
            let doc: Vec<&&str> = lines[..at]
                .iter()
                .rev()
                .take_while(|line| line.trim_start().starts_with("///"))
                .collect();
            match doc
                .last()
                .is_some_and(|first| first.contains("Kept as a unit test: "))
            {
                true => kept += 1,
                false => unreasoned.push(format!("{}:{}", path.display(), at + 1)),
            }
        }
    }
    assert!(
        unreasoned.is_empty(),
        "a unit test whose doc does not open with `Kept as a unit test: <reason>`: {}",
        unreasoned.join(", ")
    );
    assert!(
        kept <= 8,
        "{kept} unit tests: each must meet the bar, and few do"
    );
    for lane in ["fitness", "contract", "integration"] {
        assert!(
            root().join("tests").join(lane).join("main.rs").is_file(),
            "the {lane} lane has a target"
        );
    }
    let targets: Vec<String> = fs::read_dir(root().join("tests"))
        .expect("tests")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("main.rs").is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        targets
            .iter()
            .all(|target| ["fitness", "contract", "integration"].contains(&target.as_str())),
        "every test target is a lane the tests lens counts: {targets:?}"
    );
}

/// The UUIDs the fixtures may use: made up, and plain to see as made up.
const MADE_UP_IDS: [&str; 2] = ["00000000-0000-4000-8000-", "c0ffee00-0000-4000-8000-"];

/// The first private thing in `text`: a home folder, an e-mail address or a
/// session id that is not made up.
fn private_in(text: &str) -> Option<String> {
    let homes = [
        concat!("/Us", "ers/"),
        concat!("/ho", "me/"),
        concat!("C:\\", "Users\\"),
    ];
    if let Some(home) = homes.iter().find(|home| text.contains(*home)) {
        return Some(format!("a home folder `{home}`"));
    }
    let words = text.split(|c: char| c.is_whitespace() || "<>()[]{}\"'`,;".contains(c));
    for word in words {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        if let Some((name, domain)) = word.split_once('@')
            && !name.is_empty()
            && domain.contains('.')
            && domain
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c))
        {
            return Some(format!("an e-mail address `{word}`"));
        }
        if word.contains(concat!("session", "_01")) && word.len() > 20 {
            return Some(format!("a session id `{word}`"));
        }
        if is_uuid(word) && !MADE_UP_IDS.iter().any(|made_up| word.starts_with(made_up)) {
            return Some(format!("a session id `{word}`"));
        }
    }
    None
}

fn is_uuid(word: &str) -> bool {
    let parts: Vec<&str> = word.split('-').collect();
    parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12])
        && parts
            .iter()
            .all(|part| part.chars().all(|c| c.is_ascii_hexdigit()))
}

#[test]
fn a_public_repository_holds_no_home_folder_e_mail_address_or_real_session_id() {
    // The rule finds each kind it is for.
    for (text, kind) in [
        (concat!("cd /Us", "ers/someone/code"), "a home folder"),
        (
            concat!("mail someone", "@example.org now"),
            "an e-mail address",
        ),
        (
            concat!(
                "\"session_id\":\"9f1c2d3e-1a2b-4c3d-8e9f-",
                "0123456789ab\""
            ),
            "a session id",
        ),
        (
            concat!(
                "https://claude.ai/code/session",
                "_01ABCDEFGHIJKLMNOPQRSTUV"
            ),
            "a session id",
        ),
    ] {
        assert!(
            private_in(text).is_some_and(|found| found.starts_with(kind)),
            "the rule finds {kind} in {text}"
        );
    }
    assert_eq!(
        private_in("\"session_id\":\"00000000-0000-4000-8000-000000000101\""),
        None,
        "a made-up id passes"
    );

    let mut found = Vec::new();
    for path in files() {
        let Ok(text) = fs::read_to_string(root().join(&path)) else {
            continue;
        };
        if let Some(what) = private_in(&text) {
            found.push(format!("{}: {what}", path.display()));
        }
    }
    assert!(
        found.is_empty(),
        "private data in the repository:\n{}",
        found.join("\n")
    );
}
