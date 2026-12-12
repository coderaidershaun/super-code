//! Provides the rules the shipped configs keep with each other and with the README —
//! the repository's own default config and policy are the ones `super-code` writes, the
//! policy names only real commands, every text the prompt notes append exists,
//! and the README lists the same purposes — to support configs edited in one place so
//! that a purpose or text that drifts out of step fails here, not in a person's job.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde_yaml_ng::Value;

fn read(path: &str) -> String {
    fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path))
        .expect("a shipped file")
}

fn yaml(path: &str) -> Value {
    serde_yaml_ng::from_str(&read(path)).expect("shipped YAML parses")
}

/// Every string value under a key in `keys`, at any depth of `value`.
fn values_of(value: &Value, keys: &[&str], found: &mut BTreeSet<String>) {
    match value {
        Value::Mapping(map) => {
            for (key, inner) in map {
                if key.as_str().is_some_and(|key| keys.contains(&key)) {
                    match inner {
                        Value::String(text) => {
                            found.insert(text.clone());
                        }
                        Value::Sequence(items) => {
                            found.extend(items.iter().filter_map(Value::as_str).map(str::to_owned));
                        }
                        _ => {}
                    }
                }
                values_of(inner, keys, found);
            }
        }
        Value::Sequence(items) => items.iter().for_each(|item| values_of(item, keys, found)),
        _ => {}
    }
}

/// The purposes the shipped default config holds.
fn default_purposes() -> BTreeSet<String> {
    let Value::Mapping(map) = yaml("src/config/default.yaml") else {
        panic!("the default config is a mapping");
    };
    map.keys()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_shipped_configs_agree_with_each_other_with_the_repository_and_with_the_readme() {
    // The repository's own default config is byte for byte the one super-code writes.
    assert!(
        read(".super-code/config-default.yaml") == read("src/config/default.yaml"),
        ".super-code/config-default.yaml differs from src/config/default.yaml; copy it over"
    );

    assert_eq!(
        read(".super-code/config-codex-agy.yaml"),
        read("src/config/codex-agy.yaml"),
        "the named mixed profile must match the one installed by init"
    );

    // The policy names only commands that exist, keeps to its budget, and the
    // repository's own copy is the one super-code writes.
    let purposes = default_purposes();
    let help = std::process::Command::new(env!("CARGO_BIN_EXE_super-code"))
        .arg("--help")
        .output()
        .expect("super-code --help");
    let help = String::from_utf8_lossy(&help.stdout).into_owned();
    let mut commands: Vec<&str> = help
        .split("Commands:")
        .nth(1)
        .expect("the help lists commands")
        .lines()
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .collect();
    commands.sort_unstable();
    let mut named = super_code::config::policy::COMMANDS.to_vec();
    named.sort_unstable();
    assert_eq!(
        named, commands,
        "policy::COMMANDS and the commands of super-code"
    );
    let policy = super_code::config::policy::built_in();
    assert_eq!(
        super_code::config::policy::faults(policy),
        Vec::<String>::new(),
        "the built-in policy names only commands that exist"
    );
    let body = policy.split("## Sources").next().unwrap_or_default();
    assert!(
        body.split_whitespace().count() < 1_500 && policy.split_whitespace().count() < 1_900,
        "the built-in policy keeps to its budget: under 1,500 words before its sources"
    );
    assert!(
        read(".super-code/policy.md") == read("src/config/policy.md"),
        ".super-code/policy.md differs from src/config/policy.md; copy it over"
    );

    // Every text the prompt notes append is under `texts`.
    let notes = yaml("src/config/prompt.yaml");
    let texts: BTreeSet<String> = notes["texts"]
        .as_mapping()
        .expect("the notes have texts")
        .keys()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let mut appended = BTreeSet::new();
    values_of(&notes, &["append", "always"], &mut appended);
    assert!(!appended.is_empty(), "the notes append texts");
    let unknown: Vec<&String> = appended.difference(&texts).collect();
    assert!(
        unknown.is_empty(),
        "the notes append texts that are not under texts: {unknown:?}"
    );

    // The README's table of purposes lists exactly the default config's purposes.
    let readme = read("README.md");
    let table = readme
        .split("The default config has these purposes:")
        .nth(1)
        .expect("the README introduces the table");
    let listed: BTreeSet<String> = table
        .lines()
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .filter_map(|line| line.strip_prefix("| `"))
        .filter_map(|line| line.split_once('`'))
        .map(|(name, _)| name.to_owned())
        .collect();
    assert_eq!(
        listed, purposes,
        "the README's purposes table and the default config"
    );
}
