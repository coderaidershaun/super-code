//! Tests the packets of a job: `packets new` makes one folder per orchestrator,
//! `packets ready` refuses every broken rule and prints the screen with its hash,
//! the build starts with no approval unless the table asks the person, and then
//! `packets confirm` holds the person's yes to exactly those files.

use std::fs;

use crate::support::{Fake, stderr_of};

pub const CONFIG: &str = "\
code-orchestration: { vendor: claude, model: sonnet, effort: high }
system-1: { vendor: claude, model: haiku, effort: low }
ask-claude: { vendor: claude, model: haiku, effort: low }
freehand: { vendor: claude, model: opus, effort: high }
freehand-hard: { vendor: claude, model: fable, effort: high }
worker: { vendor: claude, model: sonnet, effort: medium }
critic: { vendor: claude, model: opus, effort: high }
challenger: { vendor: claude, model: fable, effort: high }
code-clean-prune: { vendor: claude, model: haiku, effort: low }
code-clean-ergonomics: { vendor: claude, model: haiku, effort: low }
code-clean-architecture: { vendor: claude, model: haiku, effort: low }
code-clean-tests: { vendor: claude, model: haiku, effort: low }
code-clean-commenting: { vendor: claude, model: haiku, effort: low }
code-clean-small: { vendor: claude, model: haiku, effort: low }
code-clean-audit: { vendor: claude, model: haiku, effort: low }
";

/// system-1's answers to the questions of the built-in table: `yes` true,
/// every other false.
pub fn answers(yes: &[&str]) -> String {
    let questions = [
        "checkable",
        "decomposable",
        "hard",
        "hard_to_judge",
        "irreversible",
        "sequential",
        "too_big",
        "volume",
    ];
    let answers: serde_json::Map<String, serde_json::Value> = questions
        .iter()
        .map(|id| (id.to_string(), serde_json::Value::from(yes.contains(id))))
        .collect();
    crate::decide::claude_stream(&serde_json::Value::from(answers).to_string())
}

pub const VALIDATION: &str = "\
version: 1
good: The file `out.txt` says hello.
must:
  - id: M1
    check: \"`out.txt` holds the word hello.\"
    run: grep -q hello out.txt
negotiable:
  - id: N1
    check: \"`notes.md` names the file.\"
    observe: \"`notes.md` has a line naming `out.txt`.\"
";

/// A project with a fake Claude, a confirmed brief and two orchestrators.
pub fn project() -> Fake {
    let fake = Fake::without_vendor();
    fake.install("claude");
    fake.write_config("default", CONFIG);
    fake.set("stdout", &answers(&["checkable"]));
    let job = fake.project_file(".super-code/jobs/1");
    fs::create_dir_all(&job).expect("job folder");
    fs::write(job.join("brief.md"), "Write out.txt.\n").expect("brief");
    fs::write(
        job.join("orchestrators.txt"),
        "label=\"Hello file\"\nlabel=Notes\n",
    )
    .expect("list");
    fake
}

/// The project with both packets written as `validation` says.
pub fn written(validation: &str) -> Fake {
    let fake = project();
    fake.stdout_of(&["packets", "new", "1"]);
    for packet in ["o1", "o2"] {
        let dir = fake.project_file(&format!(".super-code/jobs/1/{packet}"));
        fs::write(dir.join("job.md"), "Write out.txt with the word hello.\n").expect("job");
        fs::write(dir.join("validation.yaml"), validation).expect("validation");
    }
    fake
}

/// The hash on the screen of `packets ready`: on its start line, or on its
/// confirm line when the table asks the person.
pub fn hash_of(screen: &str) -> String {
    let line = screen
        .lines()
        .find(|line| line.starts_with("To start:") || line.starts_with("To confirm:"))
        .expect("a start or confirm line");
    line.rsplit(' ').next().expect("a hash").to_owned()
}

/// Sets who approves the build in the project's orchestration table.
pub fn set_confirm(fake: &Fake, who: &str) {
    // Any command that reads the table writes it when it is missing.
    fake.super_code(&["config", "check"])
        .output()
        .expect("config check");
    let path = fake.project_file(".super-code/config-orchestration.yaml");
    let table = fs::read_to_string(&path).expect("table");
    assert!(table.contains("confirm: none"), "{table}");
    fs::write(
        &path,
        table.replace("confirm: none", &format!("confirm: {who}")),
    )
    .expect("edit");
}

/// The project with both packets written and made ready: with no approval
/// asked, what `ready` showed is what `start` starts.
pub fn confirmed(validation: &str) -> Fake {
    let fake = written(validation);
    fake.stdout_of(&["packets", "ready", "1"]);
    fake
}

#[test]
fn new_makes_a_folder_for_each_orchestrator_and_prints_the_authoring_text() {
    let fake = project();

    let printed = fake.stdout_of(&["packets", "new", "1"]);

    assert!(printed.starts_with("Write one packet for each orchestrator"));
    assert!(printed.contains("Then run `super-code packets ready 1`."));
    assert!(printed.contains("o1  \"Hello file\"  "));
    assert!(printed.contains("o2  \"Notes\"  "));
    let o1 = fake.project_file(".super-code/jobs/1/o1");
    assert_eq!(fs::read_to_string(o1.join("job.md")).expect("job"), "");
    assert!(
        fs::read_to_string(o1.join("validation.yaml"))
            .expect("skeleton")
            .contains("# must: 1 to 12 checks")
    );
    let again = fake.super_code(&["packets", "new", "1"]).assert().code(1);
    assert!(stderr_of(again.get_output()).contains("its packets exist already"));
}

#[test]
fn new_needs_the_list_of_orchestrators() {
    let fake = project();
    fs::remove_file(fake.project_file(".super-code/jobs/1/orchestrators.txt")).expect("remove");

    let assert = fake.super_code(&["packets", "new", "1"]).assert().code(1);

    assert!(stderr_of(assert.get_output()).contains("run `super-code orchestrators --brief-file"));
}

#[test]
fn ready_refuses_the_skeleton_and_lists_every_fault() {
    let fake = project();
    fake.stdout_of(&["packets", "new", "1"]);

    let assert = fake.super_code(&["packets", "ready", "1"]).assert().code(1);

    let faults = String::from_utf8_lossy(&assert.get_output().stdout).into_owned();
    assert!(faults.contains("o1/job.md: it is empty"));
    assert!(faults.contains("o2/validation.yaml: good must be 1 to 3 sentences"));
    assert!(faults.contains("o1/validation.yaml: there must be 1 to 12 musts; there are 0"));
    assert!(
        stderr_of(assert.get_output()).starts_with("error: 6 fault(s) in the packets of job 1")
    );
}

#[test]
fn ready_fits_each_job_and_prints_the_screen_with_a_stable_hash() {
    let fake = written(VALIDATION);

    let screen = fake.stdout_of(&["packets", "ready", "1"]);
    let again = fake.stdout_of(&["packets", "ready", "1"]);

    assert!(screen.starts_with("Job 1: 2 orchestrator(s).\no1 \"Hello file\"\n"));
    assert!(
        screen
            .contains("   M1 `out.txt` holds the word hello.\n      run: grep -q hello out.txt\n")
    );
    assert!(screen.contains("   + 1 negotiable (super-code packets show 1 --all)"));
    assert!(screen.contains("A must that cannot be met stops the whole request."));
    assert_eq!(hash_of(&screen).len(), 8);
    assert_eq!(hash_of(&screen), hash_of(&again));
    let fitted = fake.project_file(".super-code/jobs/1/o1/fitted.md");
    assert_eq!(
        fs::read_to_string(fitted).expect("fitted"),
        "Write out.txt with the word hello.\n"
    );
}

#[test]
fn ready_with_no_approval_ends_with_the_config_to_check_and_the_start_of_the_build() {
    let fake = written(VALIDATION);

    let screen = fake.stdout_of(&["packets", "ready", "1"]);

    let config = screen
        .lines()
        .find_map(|line| line.strip_prefix("   Config file: "))
        .expect("the config is named");
    let hash = hash_of(&screen);
    let end = format!(
        "A must that cannot be met stops the whole request.\n\
         Check the models.\n   \
         Config file: {config}\n   \
         It was there before this job began.\n   \
         Check the vendor, model and effort it gives each role above; if one is wrong, stop the build and edit the file.\n\
         The build starts now; no approval is asked (confirm: none in config-orchestration.yaml).\n   \
         Watch it: super-code watch\n   \
         Stop it: super-code packets stop 1\n\
         To start: super-code packets start 1   # hash {hash}\n"
    );
    assert!(screen.ends_with(&end), "{screen}");
    assert!(!screen.contains("Choose one"), "{screen}");
}

#[test]
fn a_table_written_before_the_setting_asks_no_one() {
    let fake = written(VALIDATION);
    set_confirm(&fake, "none");
    let path = fake.project_file(".super-code/config-orchestration.yaml");
    let table = fs::read_to_string(&path).expect("table");
    fs::write(&path, table.replace("confirm: none\n", "")).expect("old table");

    let screen = fake.stdout_of(&["packets", "ready", "1"]);

    assert!(
        screen.contains("\nTo start: super-code packets start 1   # hash "),
        "{screen}"
    );
    assert!(!screen.contains("To confirm:"), "{screen}");
}

#[test]
fn ready_ends_with_the_config_to_check_and_the_choice_whose_first_option_builds() {
    let fake = written(VALIDATION);
    set_confirm(&fake, "person");

    let screen = fake.stdout_of(&["packets", "ready", "1"]);

    let config = screen
        .lines()
        .find_map(|line| line.strip_prefix("   Config file: "))
        .expect("the config is named");
    assert!(config.starts_with('/') && config.ends_with("/work/.super-code/config-default.yaml"));
    let hash = hash_of(&screen);
    let end = format!(
        "A must that cannot be met stops the whole request.\n\
         Before you build, check the models.\n   \
         Config file: {config}\n   \
         It was there before this job began.\n   \
         Check that you are happy with the vendor, model and effort it gives each role above.\n\
         Choose one; the first is recommended:\n   \
         1. Build it: start the orchestrators above, with these models\n   \
         2. Change something: say what, and the lead changes the packets and shows this screen again\n   \
         3. Check the models first: edit the config file named above, then the lead shows this screen again\n   \
         4. Stop: start nothing; the job folder is kept\n\
         To confirm: super-code packets confirm 1 --said \"Build it\" --hash {hash}\n"
    );
    assert!(screen.ends_with(&end), "{screen}");
    // A config that super-code start wrote for this job is named as new.
    fs::write(
        fake.project_file(".super-code/jobs/1/config-created.txt"),
        "x\n",
    )
    .expect("note");
    let again = fake.stdout_of(&["packets", "ready", "1"]);
    assert!(again.contains(&format!(
        "   Config file: {config}\n   super-code created it when this job started, because there was none, with super-code's default models.\n"
    )), "{again}");
}

#[test]
fn confirm_takes_only_the_build_option_and_tells_the_lead_what_another_means() {
    let fake = written(VALIDATION);
    set_confirm(&fake, "person");
    let hash = hash_of(&fake.stdout_of(&["packets", "ready", "1"]));
    let confirm = |said: &str| {
        let args = ["packets", "confirm", "1", "--hash", &hash, "--said", said];
        fake.super_code(&args).output().expect("run confirm")
    };

    for (said, reason) in [
        ("Stop", "the person chose to stop: start nothing"),
        (
            "Check the models first",
            "wait until they have edited the config file",
        ),
        ("Change something", "ask what, change the packets"),
        (
            "yes, go ahead",
            "only \"Build it\" confirms; ask the person with the choice",
        ),
    ] {
        let refused = confirm(said);
        assert_eq!(refused.status.code(), Some(1), "{said}");
        assert!(
            stderr_of(&refused).contains(reason),
            "{said}: {}",
            stderr_of(&refused)
        );
    }
    let refused = fake
        .super_code(&["packets", "start", "1"])
        .output()
        .expect("start");
    assert!(stderr_of(&refused).contains("it is not confirmed"));

    let confirmed = confirm("Build it (Recommended)");
    assert!(confirmed.status.success(), "{}", stderr_of(&confirmed));
}

#[test]
fn ready_after_the_models_change_shows_the_new_models_and_a_new_hash() {
    let fake = written(VALIDATION);
    let before = fake.stdout_of(&["packets", "ready", "1"]);
    let runs = crate::support::listed_runs(&fake).lines().count();

    fake.write_config(
        "default",
        &CONFIG.replace(
            "freehand: { vendor: claude, model: opus",
            "freehand: { vendor: claude, model: sonnet",
        ),
    );
    let after = fake.stdout_of(&["packets", "ready", "1"]);

    assert!(
        before.contains("worker: freehand = claude/opus/high;"),
        "{before}"
    );
    assert!(
        after.contains("worker: freehand = claude/sonnet/high;"),
        "{after}"
    );
    assert_ne!(hash_of(&before), hash_of(&after));
    assert_eq!(
        crate::support::listed_runs(&fake).lines().count(),
        runs,
        "system-1 is not asked again"
    );
}

#[test]
fn confirm_refuses_a_hash_of_files_that_changed_since() {
    let fake = written(VALIDATION);
    set_confirm(&fake, "person");
    let screen = fake.stdout_of(&["packets", "ready", "1"]);
    let validation = fake.project_file(".super-code/jobs/1/o2/validation.yaml");
    fs::write(&validation, VALIDATION.replace("hello", "hullo")).expect("edit");

    let assert = fake
        .super_code(&[
            "packets",
            "confirm",
            "1",
            "--hash",
            &hash_of(&screen),
            "--said",
            "Build it",
        ])
        .assert()
        .code(1);

    assert!(stderr_of(assert.get_output()).contains("changed since that screen"));
    let screen = fake.stdout_of(&["packets", "ready", "1"]);
    let confirmed = fake.stdout_of(&[
        "packets",
        "confirm",
        "1",
        "--hash",
        &hash_of(&screen),
        "--said",
        "Build it",
    ]);
    assert!(confirmed.starts_with("confirmed job=1 hash="));
}

#[test]
fn orchestrators_saves_its_list_beside_a_brief_in_a_job_folder() {
    let fake = project();
    fake.write_config("default", CONFIG);
    let answer = r#"{"orchestrators":[{"label":"One"},{"label":"Two words"}]}"#;
    fake.set("stdout", &crate::decide::claude_stream(answer));
    let brief = fake.project_file(".super-code/jobs/1/brief.md");

    let printed = fake.stdout_of(&[
        "orchestrators",
        "--brief-file",
        brief.to_str().expect("utf8"),
    ]);

    let saved = fs::read_to_string(fake.project_file(".super-code/jobs/1/orchestrators.txt"))
        .expect("saved");
    assert_eq!(saved, printed);
    assert_eq!(saved, "label=One\nlabel=\"Two words\"\n");
    let decision: serde_json::Value =
        serde_json::from_str(&fake.stdout_of(&["show", "--json"])).expect("json");
    assert_eq!(decision["job"], "1", "the decision shows under its job");
}

#[test]
fn a_run_tells_its_agent_its_own_id_and_records_its_parent_job_and_packet() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");

    fake.super_code(&["run", "--purpose", "ask-claude", "x"])
        .env("SUPER_CODE_RUN", "41")
        .env("SUPER_CODE_JOB", "3")
        .env("SUPER_CODE_PACKET", "/jobs/3/o2")
        .assert()
        .success();

    let environment = fake.environment();
    assert!(environment.contains("SUPER_CODE_RUN=1\n"));
    assert!(environment.contains("SUPER_CODE_PACKET=/jobs/3/o2\n"));
    assert!(environment.contains("SUPER_CODE_DATABASE_URL="));
    let record: serde_json::Value =
        serde_json::from_str(&fake.stdout_of(&["show", "1", "--json"])).expect("json");
    assert_eq!(record["parent"], 41);
    assert_eq!(record["job"], "3");
    assert_eq!(record["packet"], "/jobs/3/o2");
}

#[test]
fn a_store_named_by_a_relative_path_reaches_the_agent_as_a_real_path() {
    let fake = Fake::replaying("claude", "claude_tool.jsonl");

    fake.super_code(&["run", "--purpose", "ask-claude", "x"])
        .env("SUPER_CODE_PROJECT", "relative-store")
        .assert()
        .success();

    let environment = fake.environment();
    let store = environment
        .lines()
        .find_map(|line| line.strip_prefix("SUPER_CODE_PROJECT="))
        .expect("the store is named");
    assert!(
        store.starts_with('/') && store.ends_with("/work/relative-store"),
        "{store}"
    );
}
