//! Provides repository-wide rules, to support safe changes so that stray files,
//! private data, unguarded Git calls and uncounted tests fail the build.

use crate::support::GIT_REPOSITORY_VARIABLES;
use std::collections::BTreeMap;
use std::{fs, path::Path};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

/// Include dotfiles and untracked work while respecting Git ignores.
fn files() -> impl Iterator<Item = std::path::PathBuf> {
    ignore::WalkBuilder::new(ROOT)
        .hidden(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .sort_by_file_name(Ord::cmp)
        .build()
        .map(|entry| entry.expect("walk repository"))
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(|entry| entry.into_path())
}

fn rust_files() -> impl Iterator<Item = (String, String)> {
    files().filter_map(|path| {
        let relative = path.strip_prefix(ROOT).unwrap();
        if path.extension()? != "rs" || relative.starts_with("tests/fixtures") {
            return None;
        }
        let text = fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
        Some((relative.display().to_string(), text))
    })
}

#[test]
fn rust_files_describe_their_purpose_and_stay_within_500_lines() {
    let mut broken = Vec::new();
    for (file, text) in rust_files() {
        let path = Path::new(ROOT).join(&file);
        if let Some(fault) = super_code::commands::codebase::opening_fault(&path) {
            broken.push(format!("{file}: {fault}"));
        }
        let doc = text.lines().map_while(|line| line.strip_prefix("//!"));
        let opening = doc.map(str::trim).collect::<Vec<_>>().join(" ");
        let first = opening.split("  ").next().unwrap();
        let purpose = first.starts_with("Provides ");
        let why = first.contains(" to support ") && first.contains(" so that ");
        if !(purpose && why) {
            let required = "`Provides …, to support … so that …`";
            broken.push(format!("{file}: expected {required}"));
        }
        let lines = text.lines().count();
        if lines > 500 {
            broken.push(format!("{file}: {lines} lines, limit 500"));
        }
    }
    assert!(broken.is_empty(), "{}", broken.join("\n"));
}

#[test]
fn source_modules_have_one_root_and_two_to_twelve_children_within_three_levels() {
    let src = Path::new(ROOT).join("src");
    let mut children = BTreeMap::new();
    for file in files().filter(|p| p.starts_with(&src) && p.extension().is_some_and(|e| e == "rs"))
    {
        let dir = file.parent().unwrap();
        if dir == src {
            continue;
        }
        let count = children.entry(dir.to_owned()).or_insert(0);
        *count += usize::from(file.file_name().unwrap() != "mod.rs");
    }
    // Asset-only directories do not define Rust modules.
    for folder in children.keys().cloned().collect::<Vec<_>>() {
        let parent = folder.parent().unwrap();
        if parent != src {
            *children.entry(parent.to_owned()).or_default() += 1;
        }
    }
    for (dir, count) in children {
        let name = dir.strip_prefix(&src).unwrap();
        assert!(dir.join("mod.rs").is_file(), "{name:?} needs mod.rs");
        assert!(!dir.with_extension("rs").exists(), "{name:?} has two roots");
        assert!(name.components().count() <= 3, "{name:?} is too deep");
        assert!((2..=12).contains(&count), "{name:?} has {count} children");
    }
}

#[test]
fn only_the_two_git_helpers_can_start_git_and_both_clear_hook_variables() {
    let start = concat!("Command::new(\"", "git\")");
    let mut starts = Vec::new();
    for (file, text) in rust_files() {
        starts.extend(std::iter::repeat_n(file, text.matches(start).count()));
    }
    starts.sort();
    assert_eq!(starts, ["src/packets/git.rs", "tests/support/mod.rs"]);
    let production = super_code::packets::git::REPOSITORY_VARIABLES;
    assert_eq!(production, GIT_REPOSITORY_VARIABLES);
}

#[test]
fn every_test_is_in_a_counted_lane_or_one_of_eight_justified_unit_tests() {
    let mut kept = 0;
    for (file, text) in rust_files().filter(|(file, _)| file.starts_with("src/")) {
        let mut doc = None;
        for (at, line) in text.lines().map(str::trim).enumerate() {
            if line.starts_with("///") {
                doc.get_or_insert(line);
                continue;
            }
            if line == "#[test]" {
                let reason = doc.is_some_and(|first| first.contains("Kept as a unit test: "));
                let rule = "`Kept as a unit test: <reason>`";
                assert!(reason, "{file}:{} missing {rule}", at + 1);
                kept += 1;
            }
            doc = None;
        }
    }
    assert!(kept <= 8, "{kept} unit tests, limit 8");
    let mut lanes = Vec::new();
    for entry in fs::read_dir(Path::new(ROOT).join("tests")).unwrap() {
        let path = entry.unwrap().path();
        if path.join("main.rs").is_file() || path.extension().is_some_and(|ext| ext == "rs") {
            lanes.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    lanes.sort();
    assert_eq!(lanes, ["contract", "fitness", "integration"]);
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
    let allowed = |s: &str, extra: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    let words = text.split(|c: char| c.is_whitespace() || "<>()[]{}\"'`,;".contains(c));
    for word in words {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        if let Some((name, domain)) = word.split_once('@')
            && !name.is_empty()
            && domain.contains('.')
            && allowed(name, "._%+-")
            && allowed(domain, ".-")
        {
            return Some(format!("an e-mail address `{word}`"));
        }
        let session = word.contains(concat!("session", "_01")) && word.len() > 20;
        let uuid = is_uuid(word) && !MADE_UP_IDS.iter().any(|prefix| word.starts_with(prefix));
        if session || uuid {
            return Some(format!("a session id `{word}`"));
        }
    }
    None
}

fn is_uuid(word: &str) -> bool {
    let hex = |part: &str| part.bytes().all(|byte| byte.is_ascii_hexdigit());
    word.split('-').all(hex) && word.split('-').map(str::len).eq([8, 4, 4, 4, 12])
}

#[test]
fn no_private_home_address_or_session_is_published() {
    let email = concat!("mail someone", "@example.org now");
    let id = "9f1c2d3e-1a2b-4c3d-8e9f-";
    let session = format!("\"session_id\":\"{id}0123456789ab\"");
    let prefix = "https://claude.ai/code/session";
    let url = format!("{prefix}_01ABCDEFGHIJKLMNOPQRSTUV");
    let home = concat!("cd /Us", "ers/someone/code");
    for (text, kind) in [
        (home, "a home folder"),
        (email, "an e-mail address"),
        (&session, "a session id"),
        (&url, "a session id"),
    ] {
        assert!(private_in(text).unwrap().starts_with(kind), "{text}");
    }
    let fixture = "\"session_id\":\"00000000-0000-4000-8000-000000000101\"";
    assert_eq!(private_in(fixture), None);
    let mut found = Vec::new();
    for path in files() {
        if let Ok(text) = fs::read_to_string(&path)
            && let Some(what) = private_in(&text)
        {
            let file = path.strip_prefix(ROOT).unwrap();
            found.push(format!("{}: {what}", file.display()));
        }
    }
    assert!(found.is_empty(), "private data:\n{}", found.join("\n"));
}
