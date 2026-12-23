//! Provides interrupted cleanup trials, to support reliable delivery
//! so that recovery preserves edits and rechecks the confirmed validation.

use std::fs;

use super::{QUOTA, VALIDATION, assert_has, report};

#[test]
fn cleanup_keeps_an_interrupted_checkout_and_resumes_before_delivery() {
    let fake = crate::support::job::merged(VALIDATION, &[]);
    fake.set(
        "act",
        r#"case "$(cat)" in
        *"You are the clean-up orchestrator"*)
            echo progress > notes
            cp "$FAKE_STATE/quota" "$FAKE_STATE/stdout-${FAKE_CALL##*-}" ;;
    esac"#,
    );
    fake.set("quota", QUOTA);
    let error = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(&error, &["capacity", "super-code clean 1"]);
    fake.rejects(&["packets", "remove", "1"], "super-code clean 1");
    let last = fake.calls();
    fake.rejects(
        &["run", "--resume", &last.to_string(), "bypass"],
        "super-code clean 1",
    );
    assert_eq!(fake.calls(), last);
    assert_eq!(
        fs::read_to_string(fake.path("work-super-code/1/merged/notes")).unwrap(),
        "progress\n"
    );
    // On re-entry a vendor can reject its old session. Another explicit
    // attempt must be able to start fresh without dropping the edit.
    fake.set("act", "true");
    fake.set(
        &format!("stdout-{}", last + 1),
        r#"{"type":"result","is_error":true,"result":"Session not found."}"#,
    );
    fake.rejects(&["clean", "1"], "super-code clean 1");
    assert!(fake.call(last + 1).0.iter().any(|a| a == "--resume"));
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &["job=1 status=failed"],
    );
    assert_eq!(
        report(&fake, &["resume", "1"])["next"],
        "super-code clean 1"
    );
    let last = last + 1;
    fake.set(
        "act",
        r#"cat notes > "$FAKE_STATE/continued"
cat notes >> out.txt
rm notes
super-code clean keep --concern ergonomics --message "Add notes" > "$FAKE_STATE/kept""#,
    );
    let report = fake.stdout_of(&["clean", "1"]);
    assert_eq!(fake.record(&(last + 1).to_string())["resumed_from"], last);
    assert!(!fake.call(last + 1).0.iter().any(|a| a == "--resume"));
    assert_eq!(fake.read_state("continued"), "progress\n");
    assert_eq!(
        fake.git("show super-code/1/result:out.txt"),
        "hello\nprogress\n"
    );
    assert_has(&report, &["How would you like to finish job 1?"]);
}

#[test]
fn interrupted_conflict_resolution_keeps_the_index_and_resumes_the_same_checkout() {
    let fake = crate::support::job::merged_with_mode(VALIDATION, &[], "commit");
    fake.commit("out.txt", "theirs\n", "theirs");
    crate::support::job::act(&fake, "", "echo 'theirs' > out.txt");
    fake.set("stdout-4", QUOTA);
    let message = fake.refused(&["packets", "verify", "1"], 1);
    assert_has(&message, &["run 4", "capacity", "super-code clean 1"]);
    let previous = fake.record("4");
    let checkout = std::path::Path::new(previous["cwd"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(checkout.join("out.txt")).unwrap(),
        "theirs\n"
    );
    assert_eq!(fake.git("log --format=%s"), "theirs\nbase\n");
    fake.set("act", "echo hello >> out.txt");
    assert_has(
        &fake.stdout_of(&["clean", "1"]),
        &["an agent resolved conflicts in out.txt"],
    );
    let run = fake.record("5");
    assert_eq!(run["resumed_from"], 4);
    assert_eq!(run["cwd"], previous["cwd"]);
    assert_eq!(fake.read("out.txt"), "theirs\nhello\n");
    assert!(!checkout.exists());
}

#[test]
fn cleanup_refuses_a_changed_validation_even_after_the_build_commit() {
    let fake = crate::support::job::merged_with_mode(VALIDATION, &[], "none");
    fake.packets("verify");
    let last = fake.calls();
    fake.write_job(
        "o1/validation.yaml",
        &VALIDATION.replace("grep -q hello out.txt", "touch changed"),
    );
    let refused = fake.refused(&["clean", "1"], 3);
    assert_has(&refused, &["validation-changed"]);
    assert_eq!(fake.calls(), last);
}
