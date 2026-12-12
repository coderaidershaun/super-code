//! Provides checks on the shipped configuration, to support consistent installs
//! so that the repository, policy, prompts and README cannot silently diverge.

use crate::support::Fake;
use serde_yaml_ng::Value;
use std::collections::BTreeSet;
use super_code::config::policy;

fn names(value: &Value) -> BTreeSet<&str> {
    let map = value.as_mapping().expect("YAML mapping");
    map.keys()
        .map(|name| name.as_str().expect("string key"))
        .collect()
}

#[test]
fn repository_profiles_match_installation_and_the_readme_lists_every_purpose() {
    for name in ["default", "codex-agy"] {
        let installed = std::fs::read(format!(".super-code/config-{name}.yaml")).unwrap();
        let shipped = std::fs::read(format!("src/config/{name}.yaml")).unwrap();
        assert!(
            installed == shipped,
            "config-{name}.yaml differs from {name}.yaml"
        );
    }
    let defaults: Value =
        serde_yaml_ng::from_str(include_str!("../../src/config/default.yaml")).unwrap();
    let readme = include_str!("../../README.md");
    let header = "The default config has these purposes:";
    let (_, table) = readme.split_once(header).unwrap();
    let rows = table
        .lines()
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'));
    let purposes = rows.filter_map(|row| Some(row.strip_prefix("| `")?.split_once('`')?.0));
    assert_eq!(purposes.collect::<BTreeSet<_>>(), names(&defaults));
}

#[test]
fn policy_matches_the_cli_and_stays_inside_its_word_budget() {
    let help = Fake::without_vendor().stdout_of(&["--help"]);
    let (_, commands) = help.split_once("Commands:").unwrap();
    let mut actual: Vec<_> = commands
        .lines()
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .collect();
    actual.sort_unstable();
    let mut named = policy::COMMANDS;
    named.sort_unstable();
    assert_eq!(actual, named);
    let policy = policy::built_in();
    assert_eq!(policy, include_str!("../../.super-code/policy.md"));
    assert_eq!(policy, include_str!("../../src/config/policy.md"));
    assert_eq!(policy::faults(policy), Vec::<String>::new());
    let body = policy.split("## Sources").next().unwrap();
    assert!(body.split_whitespace().count() < 1500);
    assert!(policy.split_whitespace().count() < 1900);
}

fn appended<'a>(value: &'a Value, ids: &mut BTreeSet<&'a str>) {
    match value {
        Value::Mapping(map) => {
            for (key, inner) in map {
                if matches!(key.as_str(), Some("append" | "always")) {
                    ids.extend(inner.as_str());
                    if let Some(items) = inner.as_sequence() {
                        ids.extend(items.iter().filter_map(Value::as_str));
                    }
                }
                appended(inner, ids);
            }
        }
        Value::Sequence(items) => items.iter().for_each(|item| appended(item, ids)),
        _ => {}
    }
}

#[test]
fn every_appended_prompt_text_exists() {
    let notes: Value =
        serde_yaml_ng::from_str(include_str!("../../src/config/prompt.yaml")).unwrap();
    let mut ids = BTreeSet::new();
    appended(&notes, &mut ids);
    assert!(!ids.is_empty());
    let defined = names(&notes["texts"]);
    let missing = ids.difference(&defined).collect::<Vec<_>>();
    assert!(missing.is_empty(), "missing prompt texts: {missing:?}");
}
