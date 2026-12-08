//! Tests the clean-up after the validated commit: each lens's work is committed only
//! when it keeps to the job's files and flags and every must still passes, a small
//! change gets one run, and the job's branch is pushed at the end.

use std::fs;
use std::process::Command;

use crate::support::{Fake, stderr_of};
use crate::trees::{finish, git, started};

/// The work of each fake agent, chosen by its prompt.
const ACT: &str = r#"prompt=$(cat)
case "$prompt" in
  *"super-code ran the checks on your work"*) echo "still broken" > out.txt ;;
  *"Your lens is pruning"*) grep -v unused lib.sh > lib.tmp; mv lib.tmp lib.sh ;;
  *"Your lens is ergonomics"*) echo changed > kept.txt ;;
  *"Answer one question"*)
    path=$(printf '%s\n' "$prompt" | sed -n 's/^Write your answer as JSON to \(.*\):$/\1/p')
    echo '{"answer":"no","reasons":["The change adds one function to one file."]}' > "$path" ;;
  *"Your lens is commenting"*) grep -v SMELL lib.sh > lib.tmp; mv lib.tmp lib.sh ;;
  *"Your task: the audit"*)
    path=$(printf '%s\n' "$prompt" | sed -n 's/^Write your findings as JSON to \(.*\):$/\1/p')
    echo '{"findings":[{"severity":"blocking","file":"lib.sh","line":2,"claim":"greet says hello.","evidence":"line 2"},{"severity":"note","file":"nowhere.sh","line":3,"claim":"no such file."}]}' > "$path" ;;
  *"blocking defects"*) echo broken > out.txt ;;
  *"This change is small"*) echo new > new.txt ;;
esac
"#;

const LIB: &str = "\
# Greets the person.
greet() { echo hello; }

# SMELL: reads a global that the caller sets.
shout() { echo \"$LOUD\"; }

unused() { echo never; }
";

/// A job merged and ready for `verify`, with lib.sh added by o1.
fn merged() -> Fake {
    let (fake, packets) = started();
    fs::write(packets[0].1.join("lib.sh"), LIB).expect("lib");
    finish(&fake, "o1", &packets[0], "hello\n");
    finish(&fake, "o2", &packets[1], "hello\n");
    fake.stdout_of(&["packets", "merge", "1"]);
    fake.set("act", ACT);
    fake
}

/// A bare repository beside the project, as its `origin`.
fn with_remote(fake: &Fake) -> std::path::PathBuf {
    let remote = fake.path("remote.git");
    let made = Command::new("git")
        .args(["init", "-q", "--bare"])
        .arg(&remote)
        .status()
        .expect("git");
    assert!(made.success());
    git(
        fake,
        &["remote", "add", "origin", remote.to_str().expect("utf8")],
    );
    remote
}

#[test]
fn each_lens_is_kept_only_inside_its_limits_and_the_branch_is_pushed() {
    let fake = merged();
    let remote = with_remote(&fake);
    let table = fake.config_path("orchestration");
    let text = fs::read_to_string(&table).expect("table");
    fs::write(&table, text.replace("small_below: 50", "small_below: 1")).expect("table");

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    let lines: Vec<&str> = report.lines().collect();
    let line_of = |step: &str| {
        lines
            .iter()
            .position(|line| line.starts_with(&format!("{step} (")))
            .map_or_else(|| panic!("no {step} line in {report}"), |at| lines[at])
    };
    assert!(
        report.contains("the change has 8 changed lines, so each lens ran.\n"),
        "{report}"
    );
    assert!(
        line_of("prune").ends_with(": lib.sh; +0 -1"),
        "{}",
        line_of("prune")
    );
    assert!(
        line_of("ergonomics")
            .ends_with("discarded: it changes kept.txt, which the job did not change"),
        "{report}"
    );
    assert!(
        line_of("architecture").ends_with("no. The change adds one function to one file."),
        "{report}"
    );
    assert!(
        line_of("commenting").ends_with(
            "discarded: it removes the flag `# SMELL: reads a global that the caller sets.` at \
             lib.sh:4 while the code it flags stays"
        ),
        "{report}"
    );
    assert!(
        report.contains(
            "1 finding(s), 1 blocking; 1 dropped for want of a file and line that exist\n  \
             blocking lib.sh:2 greet says hello.\n"
        ),
        "{report}"
    );
    assert!(
        line_of("audit-fix").contains("discarded: after one retry, still o1 M1"),
        "{report}"
    );
    assert!(
        report.contains("Pushed: super-code/1/merged to origin as super-code/1, at "),
        "{report}"
    );

    let log = git(&fake, &["log", "--format=%s", "super-code/1/merged"]);
    assert!(
        log.starts_with("super-code clean-up of job 1: prune\nWrite out.txt.\n"),
        "{log}"
    );
    let message = git(&fake, &["log", "-1", "--format=%B", "super-code/1/merged"]);
    assert!(
        message.contains("Files: lib.sh.\nLines: +0 -1.\n"),
        "{message}"
    );
    let lib = git(&fake, &["show", "super-code/1/merged:lib.sh"]);
    assert!(lib.contains("# SMELL: reads a global") && !lib.contains("unused"));
    let out = git(&fake, &["show", "super-code/1/merged:out.txt"]);
    assert_eq!(out, "hello\n", "the broken fix is not kept");
    let pushed = Command::new("git")
        .args(["rev-parse", "super-code/1"])
        .current_dir(&remote)
        .output()
        .expect("git");
    assert_eq!(
        String::from_utf8_lossy(&pushed.stdout),
        git(&fake, &["rev-parse", "super-code/1/merged"])
    );
    assert_eq!(git(&fake, &["log", "--format=%s"]), "base\n");
}

#[test]
fn a_small_change_gets_one_run_and_a_second_clean_runs_nothing_again() {
    let fake = merged();
    let early = fake.super_code(&["clean", "1"]).assert().code(1);
    assert!(stderr_of(early.get_output()).contains("it has no validated commit"));

    let report = fake.stdout_of(&["packets", "verify", "1"]);
    let calls = fake.calls();
    let again = fake.stdout_of(&["clean", "1"]);
    let twice = fake
        .super_code(&["packets", "verify", "1"])
        .assert()
        .code(1);

    assert!(
        report.contains("fewer than 50, so one run of code-clean-small took the place"),
        "{report}"
    );
    assert!(
        report.contains("changed nothing; new files are never kept: new.txt\n"),
        "{report}"
    );
    assert!(
        report.contains("Not pushed: the repository has no remote."),
        "{report}"
    );
    assert_eq!(fake.calls(), calls, "a recorded step is not run again");
    assert!(again.starts_with("Clean-up of job 1"), "{again}");
    assert!(stderr_of(twice.get_output()).contains("run `super-code clean 1` to resume"));
}

#[test]
fn a_lens_that_breaks_a_must_is_resumed_once_with_the_failure() {
    let fake = merged();
    fake.set(
        "act",
        r#"prompt=$(cat)
case "$prompt" in
  *"super-code ran the checks on your work"*) echo hello > out.txt ;;
  *"This change is small"*) echo bye > out.txt; grep -v unused lib.sh > lib.tmp; mv lib.tmp lib.sh ;;
esac
"#,
    );

    let report = fake.stdout_of(&["packets", "verify", "1"]);

    assert!(report.contains("after one retry, committed "), "{report}");
    let retry = fs::read_to_string(fake.project_file(".super-code/jobs/1/clean/small-retry.md"))
        .expect("the retry's prompt");
    assert!(
        retry.contains("o1 M1 (`grep -q hello out.txt`): exit 1 (expected 0)"),
        "{retry}"
    );
    assert_eq!(
        git(&fake, &["show", "super-code/1/merged:out.txt"]),
        "hello\n"
    );
    assert!(!git(&fake, &["show", "super-code/1/merged:lib.sh"]).contains("unused"));
}
