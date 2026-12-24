//! Provides a real cleanup trial, to support mandatory inspections so that
//! a small job cannot silently skip its project's coding standards.

use crate::support::job::{VALIDATION, act, commit_base, edit_table, project_with_defaults};
use crate::support::{Fake, assert_has};
use std::fs;

fn trial() -> Fake {
    trial_with_source(false)
}

fn trial_with_source(source: bool) -> Fake {
    let fake = project_with_defaults();
    fake.install_inline_skills();
    fake.packets("new");
    for packet in ["o1", "o2"] {
        fake.write_packet(packet, VALIDATION);
    }
    fake.packets("ready");
    commit_base(&fake);
    let packets = fake.start_job();
    if source {
        fs::write(
            packets[0].1.join("source.rs"),
            "// Greets.\nfn greet() {}\n",
        )
        .unwrap();
    }
    fake.merge_work(&packets, "out.txt", "hello\n");
    fake
}

const CHECKS: &str = r#"
    exec >> "$FAKE_STATE/inspection" 2>&1
    super-code clean plan 'Tiny change, review only' --concerns review
    super-code clean outcome ergonomics nothing --reason 'No changes needed'
    super-code run --tier standard --concern review 'Review too soon.'
    super-code run --tier standard --concern ergonomics,commenting 'Inspect the diff.'
    super-code clean outcome ergonomics nothing
    super-code clean outcome ergonomics nothing --reason 'No code identifiers in out.txt'
    super-code clean outcome commenting nothing --reason 'out.txt is plain text'
    super-code run --tier standard --concern review 'Review independently.'
    super-code clean outcome review done --reason 'Content matches the brief'
"#;

#[test]
fn a_review_only_plan_still_runs_the_core_skills_and_records_independent_evidence() {
    let fake = trial();
    act(&fake, CHECKS, "true");
    let report = fake.packets("verify");
    let log = fake.read_state("inspection");
    assert_has(
        &log,
        &[
            "required",
            "completed inspection",
            "before review",
            "give the evidence",
        ],
    );
    assert_has(
        &report,
        &[
            "concern ergonomics: nothing: No code identifiers",
            "concern commenting: nothing: out.txt is plain text",
            "concern review: done: Content matches the brief [run ",
            "Inspection ergonomics,commenting · run ",
            "inline skills code-names-and-types, code-simplicity, code-comments",
            "Inspection review · run ",
            "no assigned skills",
        ],
    );
    let inspections = fake.query::<String>(
        "SELECT r.prompt FROM clean_step c JOIN run r ON r.id=json_extract(c.runs,'$[0]')
         WHERE c.step IN ('concern:ergonomics','concern:commenting') ORDER BY c.position",
    );
    assert_eq!(inspections.len(), 2);
    assert_eq!(fake.query::<i64>("SELECT count(DISTINCT runs) FROM clean_step WHERE step IN ('concern:ergonomics','concern:commenting')"), [1]);
    assert_has(
        &inspections[0],
        &[
            "Rule from code-names-and-types",
            "Rule from code-simplicity",
            "Rule from code-comments",
        ],
    );
    assert!(!inspections[0].contains("Use no tools"));
    assert_eq!(
        fake.query::<String>(
            "SELECT r.role FROM clean_step c JOIN run r ON r.id=json_extract(c.runs,'$[0]')
         WHERE c.step='concern:review' AND r.skills_from='concern:review'"
        ),
        ["critic"]
    );
}

#[test]
fn an_owner_that_omits_required_inspections_can_resume_without_repeating_verification() {
    let fake = trial();
    act(
        &fake,
        "super-code clean plan 'short' --concerns review",
        "true",
    );
    fake.rejects(&["packets", "verify", "1"], "required cleanup");
    assert_eq!(fake.query::<String>("SELECT status FROM job"), ["cleaning"]);
    assert!(
        fake.query::<String>("SELECT step FROM clean_step WHERE step IN ('orchestrate','prepare')")
            .is_empty()
    );
    act(&fake, CHECKS, "true");
    assert_has(&fake.stdout_of(&["clean", "1"]), &["concern review: done"]);
    assert_eq!(
        fake.query::<i64>("SELECT count(*) FROM validated_commit"),
        [1]
    );
}

#[test]
fn missing_review_at_the_worker_limit_does_not_launch_another_owner() {
    let fake = trial();
    edit_table(&fake, &[("max_runs: 12", "max_runs: 2")]);
    let script = r#"
    exec >> "$FAKE_STATE/inspection" 2>&1
    super-code clean plan 'Check each concern separately'
    for title in ergonomics commenting; do
        super-code run --tier standard --concern "$title" 'Inspect out.txt.'
        super-code clean outcome "$title" nothing --reason 'Only plain text changed'
    done"#;
    act(&fake, script, "true");
    fake.rejects(&["packets", "verify", "1"], "raise clean.max_runs");
    let calls = fake.calls();
    fake.rejects(&["clean", "1"], "raise clean.max_runs");
    assert_eq!(fake.calls(), calls);

    edit_table(&fake, &[("max_runs: 2", "max_runs: 3")]);
    act(
        &fake,
        r#"
    super-code run --tier standard --concern review 'Review out.txt.'
    super-code clean outcome review done --reason 'Reviewed the text'"#,
        "true",
    );
    assert_has(&fake.stdout_of(&["clean", "1"]), &["Reviewed the text"]);
}

#[test]
fn an_interrupted_critic_and_an_unrecorded_outcome_fit_the_original_worker_limit() {
    let fake = trial();
    edit_table(&fake, &[("max_runs: 12", "max_runs: 2")]);
    fake.set(
        "quota",
        r#"{"type":"result","is_error":true,"result":"usage limit reached","session_id":"critic"}"#,
    );
    act(
        &fake,
        CHECKS,
        r#"case "$prompt" in
        *"You are the critic agent"*)
            echo "$SUPER_CODE_RUN" > "$FAKE_STATE/critic"
            cp "$FAKE_STATE/quota" "$FAKE_STATE/stdout-${FAKE_CALL##*-}" ;;
    esac"#,
    );
    fake.rejects(&["packets", "verify", "1"], "capacity");
    act(
        &fake,
        r#"super-code run --resume "$(cat "$FAKE_STATE/critic")" --summary"#,
        "true",
    );
    fake.rejects(&["clean", "1"], "required cleanup");
    act(
        &fake,
        "super-code clean outcome review done --reason 'Resumed review'",
        "true",
    );
    assert_has(&fake.stdout_of(&["clean", "1"]), &["Resumed review"]);
}

#[test]
fn transient_openings_do_not_count_and_review_must_cover_the_latest_kept_change() {
    let fake = trial_with_source(true);
    let script = r#"
    exec >> "$FAKE_STATE/inspection" 2>&1
    super-code clean plan 'Baseline'
    super-code run --tier standard --concern ergonomics,commenting 'Check source.rs'
    super-code clean outcome ergonomics nothing --reason 'Plain function name'
    super-code clean outcome commenting nothing --reason 'A normal line comment'
    printf '//! Greets a guest.\nfn greet() {}\n' > source.rs
    super-code clean outcome commenting done --reason 'An uncommitted repair'
    super-code clean keep --concern commenting --message 'Describe the greeting'
    super-code clean outcome commenting done --reason 'The map lists source.rs'
    super-code run --tier standard --concern review 'Review.'
    super-code clean outcome review done --reason 'Reviewed original'
    # Opening the pipe for writing waits until the resume passes its first
    # admission check. The second keep then lands before prompt input ends.
    critic=$(cat "$FAKE_STATE/critic")
    mkfifo "$FAKE_STATE/assignment"
    (
        printf '//! Greets a visitor.\nfn greet() {}\n' > source.rs
        super-code clean keep --concern commenting --message 'Clarify who is greeted' >&2
        echo 'Finish the review.'
    ) > "$FAKE_STATE/assignment" &
    writer=$!
    super-code run --resume "$critic" --prompt-file "$FAKE_STATE/assignment" \
        > "$FAKE_STATE/delayed-review" 2>&1
    kill "$writer" 2>/dev/null || true
    wait "$writer" || true
    super-code clean outcome review done --reason 'Reuse the old review'
    super-code run --resume "$critic" 'Reapprove the new change.'
"#;
    // The last real worker before the second keep is the original critic.
    act(
        &fake,
        script,
        r#"echo "$SUPER_CODE_RUN" > "$FAKE_STATE/critic""#,
    );
    fake.rejects(&["packets", "verify", "1"], "required cleanup");
    assert_has(
        &fake.read_state("delayed-review"),
        &["cannot resume a superseded review"],
    );
    assert_has(
        &fake.read_state("inspection"),
        &[
            "Always required",
            "Start the file with `//!`",
            "uncommitted",
            "changed since review",
            "cannot resume a superseded review",
        ],
    );
    act(
        &fake,
        r#"
    super-code run --tier standard --concern review 'Review the accepted change'
    super-code clean outcome review done --reason 'Reviewed new commit'"#,
        "true",
    );
    let report = fake.stdout_of(&["clean", "1"]);
    assert_has(&report, &["Reviewed new commit"]);
    assert!(!report.contains("Opening comment missing"));
    assert_eq!(
        fake.query::<i64>("SELECT count(*) FROM run WHERE skills_from='concern:review'"),
        [2]
    );
}

#[test]
fn a_managed_inspection_cannot_be_requested_by_a_standalone_caller() {
    let fake = project_with_defaults();
    fake.rejects(
        &["run", "--tier", "standard", "--concern", "review", "review"],
        "active cleanup orchestrator",
    );
    assert_eq!(fake.calls(), 0);
}

#[test]
fn older_tables_inherit_standard_checks_and_impossible_budgets_are_caught_before_work() {
    let fake = project_with_defaults();
    edit_table(
        &fake,
        &[("  required: [ergonomics, commenting, review]\n", "")],
    );
    fake.packets("new");
    for packet in ["o1", "o2"] {
        fake.write_packet(packet, VALIDATION);
    }
    let ready = ["packets", "ready", "1"];
    fake.rejects(&ready, "super-skills");
    fake.install_super_skills();
    let screen = fake.packets("ready");
    assert_has(
        &screen,
        &["Required inspections: ergonomics, commenting, review."],
    );
    let table = super_code::config::orchestration::path(&fake.work());
    let original = fs::read_to_string(&table).unwrap();
    for (skills, runs, reason) in [
        (1, 12, "ergonomics needs 2 skills"),
        (3, 1, "at least 2 runs"),
        (2, 2, "at least 3 runs"),
    ] {
        let yaml = original
            .replace("skills_max: 3", &format!("skills_max: {skills}"))
            .replace("max_runs: 12", &format!("max_runs: {runs}"));
        fs::write(&table, yaml).unwrap();
        let settings = super_code::config::orchestration::Table::load(&fake.work()).unwrap();
        assert_has(&settings.faults().join("\n"), &[reason]);
    }
    assert_eq!(fake.calls(), 0);
}
