//! Provides master capacity trials, to support queued work so that the default
//! stays at three active jobs until the user approves a higher limit.

use super::{
    Fake, LAUNCH, RESUME, STATUS, Value, database, job, project, rejected, report, wait_until,
};

const RAISE: &[&str] = &["master", "limit", "1", "4", "--user-approved"];
const JOBS: &[&str] = &["A", "B", "C", "D", "E"];
const WAIT_FOR_FOUR: &[&str] = &["master", "wait", "1", "--job", "4", "--timeout", "0"];

fn assignments(fake: &Fake, master: &str, labels: &[&str]) {
    for label in labels {
        fake.stdout_of(&["master", "add", master, label, &format!("Build {label}")]);
    }
}

fn master(labels: &[&str]) -> Fake {
    let fake = project();
    fake.set("stdout", "");
    fake.stdout_of(&["master", "start", "Build an app"]);
    assignments(&fake, "1", labels);
    fake
}

fn both_stores(database_name: &str, labels: &[&str], test: impl Fn(&Fake)) {
    let postgres = database::server().map(|server| server.new_database(database_name));
    for url in std::iter::once(None).chain(postgres.as_deref().map(Some)) {
        database::record_new_fakes_in(url);
        let fake = master(labels);
        database::record_new_fakes_in(None);
        test(&fake);
    }
}

#[track_caller]
fn snapshot(fake: &Fake, command: &[&str], limit: u64, active: u64) -> Value {
    let result = report(fake, command);
    assert_eq!(result["job_limit"], limit, "{result}");
    assert_eq!(result["active_jobs"], active, "{result}");
    result
}

#[track_caller]
fn queued(result: &Value, index: usize) {
    let job = &result["jobs"][index];
    assert_eq!(job["queued"], true, "{result}");
    assert_eq!(job["next"], "super-code master wait 1");
    assert!(job["lead"].is_null(), "{result}");
    assert!(job["supervise"].is_null(), "{result}");
    assert_eq!(job["active"], serde_json::json!([]), "{result}");
}

#[test]
fn the_next_unstarted_assignment_gets_a_released_slot_before_any_replay() {
    both_stores("master_queue", JOBS, |fake| {
        // The fifth assignment already has an approved packet. A direct
        // packet launch or worker call must respect the same admission rule.
        fake.write(".super-code/jobs/5/brief.md", "Build a greeting.");
        fake.write(".super-code/jobs/5/orchestrators.txt", "label=Greeting\n");
        fake.stdout_of(&["packets", "new", "5"]);
        fake.write(".super-code/jobs/5/o1/job.md", job::JOB_TEXT);
        fake.write(".super-code/jobs/5/o1/validation.yaml", job::VALIDATION);
        fake.stdout_of(&["packets", "ready", "5"]);
        fake.set(
            "act",
            r#"while test -d "$FAKE_STATE" && ! test -f "$FAKE_STATE/finish-$SUPER_CODE_JOB" && ! test -f "$FAKE_STATE/finish-all"; do sleep 0.1; done"#,
        );
        snapshot(fake, RESUME, 3, 0);
        let first = snapshot(fake, LAUNCH, 3, 3);
        assert_eq!(first["jobs"].as_array().unwrap().len(), 5);
        for index in 0..3 {
            assert!(first["jobs"][index]["lead"].is_number(), "{first}");
            assert_ne!(first["jobs"][index]["queued"], true);
        }
        queued(&first, 3);
        queued(&first, 4);
        queued(&snapshot(fake, LAUNCH, 3, 3), 3);
        let waiting = snapshot(fake, WAIT_FOR_FOUR, 3, 3);
        assert_eq!(waiting["reason"], "timeout");
        queued(&waiting, 3);
        let fifth = report(fake, &["resume", "5"]);
        assert_eq!(fifth["stage"], "confirmed");
        assert_eq!(fifth["queued"], true);
        assert_eq!(fifth["next"], "super-code master wait 1");
        for action in ["new", "ready", "start", "merge", "verify", "remove"] {
            fake.rejects(&["packets", action, "5"], "limit");
        }
        fake.rejects(&["packets", "finish", "5", "merge"], "limit");
        fake.rejects(
            &[
                "packets", "confirm", "5", "--hash", "deadbeef", "--said", "Build it",
            ],
            "limit",
        );
        fake.rejects(&["clean", "5"], "limit");
        let mut worker = fake.super_code(&["run", "--tier", "standard", "Write the greeting"]);
        worker.env("SUPER_CODE_JOB", "5");
        rejected(worker, "limit");
        // A repair launcher needs the reason even if a slot opens before
        // it reads the child's exit. A queued repair must never halt the project.
        fake.super_code(&[
            "run",
            "--tier",
            "strong",
            "--step",
            "mend",
            "--checkpoint-after",
            "0",
            "Repair",
        ])
        .env("SUPER_CODE_JOB", "5")
        .assert()
        .code(75);
        assert_eq!(fake.stdout_of(&["halt", "show"]), "");
        assert!(!fake.path("work-super-code/5").exists());
        fake.rejects(&["master", "launch", "1", "--retry", "4"], "limit");
        wait_until("three leads start", || fake.calls() >= 3);
        assert_eq!(fake.calls(), 3);

        fake.set("finish-2", "");
        wait_until("the second lead ends", || {
            report(fake, STATUS)["jobs"][1]["active"] == serde_json::json!([])
        });
        assert_eq!(snapshot(fake, WAIT_FOR_FOUR, 3, 2)["reason"], "attention");
        assert_eq!(snapshot(fake, RESUME, 3, 2)["jobs"][3]["queued"], false);
        let next = snapshot(fake, LAUNCH, 3, 3);
        assert_eq!(next["jobs"][1]["lead"], first["jobs"][1]["lead"]);
        assert!(next["jobs"][3]["lead"].is_number(), "{next}");
        queued(&next, 4);
        fake.rejects(&["master", "launch", "1", "--retry", "2"], "limit");
        let full = snapshot(fake, STATUS, 3, 3);
        assert_eq!(full["jobs"][1]["lead"], first["jobs"][1]["lead"]);
        assert_eq!(full["jobs"][1]["queued"], true);
        assert!(full["jobs"][1]["supervise"].is_null());
        assert!(fake.stdout_of(&["sessions", "5"]).is_empty());
        fake.set("finish-all", "");
        fake.wait_for_runs_to_end();
        assert_eq!(fake.calls(), 4);
        snapshot(fake, STATUS, 3, 0);
        fake.stdout_of(LAUNCH);
        fake.wait_for_runs_to_end();
        assert_eq!(fake.calls(), 5);
        assert!(snapshot(fake, RESUME, 3, 0)["jobs"][4]["lead"].is_number());
    });
}

#[test]
fn only_an_interactive_approved_increase_persists_and_it_applies_to_one_master() {
    both_stores("master_limit", JOBS, |fake| {
        fake.set("hold", "");
        let first = snapshot(fake, LAUNCH, 3, 3);
        fake.rejects(&["master", "limit", "1", "4"], "--user-approved");
        let mut nested = fake.super_code(RAISE);
        nested.env("SUPER_CODE_RUN", first["jobs"][0]["lead"].to_string());
        rejected(nested, "interactive");
        queued(&snapshot(fake, RESUME, 3, 3), 3);

        fake.stdout_of(RAISE);
        let approved = snapshot(fake, STATUS, 4, 3);
        assert!(approved["limit_approved_at"].is_string());
        assert!(fake.stdout_of(&["watch", "--once"]).contains("job_limit=4"));
        assert_eq!(
            snapshot(fake, RESUME, 4, 3)["limit_approved_at"],
            approved["limit_approved_at"]
        );
        let raised = snapshot(fake, LAUNCH, 4, 4);
        assert!(raised["jobs"][3]["lead"].is_number());
        queued(&raised, 4);
        fake.stdout_of(&["master", "start", "A separate app"]);
        assignments(fake, "2", &["Another"]);
        snapshot(fake, &["master", "launch", "2"], 3, 1);
        snapshot(fake, STATUS, 4, 4);
        // Reducing the limit closes admission without cancelling existing work.
        fake.stdout_of(&["master", "limit", "1", "3"]);
        queued(&snapshot(fake, LAUNCH, 3, 4), 4);
        fake.release();
        fake.wait_for_runs_to_end();
        assert_eq!(fake.calls(), 5);
        for run in 1..=4 {
            assert_eq!(fake.record(&run.to_string())["status"], "completed");
        }
        assert!(snapshot(fake, RESUME, 3, 0)["limit_approved_at"].is_null());
    });
}

#[test]
fn the_packet_of_a_departed_lead_still_occupies_one_slot() {
    let fake = master(&["Greeting", "B", "C", "D"]);
    fake.write_job("brief.md", "Build the greeting");
    fake.write_job("orchestrators.txt", "label=Greeting\n");
    fake.packets("new");
    fake.write_packet("o1", job::VALIDATION);
    fake.packets("ready");
    fake.set(
        "act",
        r#"if test "$SUPER_CODE_RUN" = 1; then
  while test -d "$FAKE_STATE" && ! test -f "$FAKE_STATE/start-packet"; do sleep 0.1; done
  super-code packets start 1 > "$FAKE_STATE/start" 2>&1
  touch "$FAKE_STATE/started"
  while test -d "$FAKE_STATE" && ! test -f "$FAKE_STATE/finish-lead"; do sleep 0.1; done
else
  while test -d "$FAKE_STATE" && ! test -f "$FAKE_STATE/finish-all"; do sleep 0.1; done
fi"#,
    );
    queued(&snapshot(&fake, LAUNCH, 3, 3), 3);
    // There is room for another run in job 1, even with all three slots in use.
    fake.set("start-packet", "");
    wait_until("the lead starts its packet", || {
        fake.path("state/started").is_file()
    });
    let together = snapshot(&fake, STATUS, 3, 3);
    assert_eq!(
        together["jobs"][0]["active"],
        serde_json::json!([1, 4]),
        "{}",
        fake.read_state("start")
    );
    queued(&together, 3);
    fake.set("finish-lead", "");
    wait_until("the lead ends before its packet", || {
        report(&fake, STATUS)["jobs"][0]["active"] == serde_json::json!([4])
    });
    queued(&snapshot(&fake, LAUNCH, 3, 3), 3);
    fake.set("finish-all", "");
    fake.wait_for_runs_to_end();
    assert_eq!(fake.calls(), 4);
}

#[test]
fn concurrent_launchers_cannot_both_take_the_final_slot() {
    both_stores("master_race", &["A", "B"], |fake| {
        fake.set("hold", "");
        snapshot(fake, LAUNCH, 3, 2);
        assignments(fake, "1", &["C", "D"]);
        let start = |id| fake.spawn_super_code(&["master", "launch", "1", "--retry", id]);
        let mut left = start("3");
        let mut right = start("4");
        assert_ne!(
            left.wait().unwrap().success(),
            right.wait().unwrap().success()
        );
        let full = snapshot(fake, STATUS, 3, 3);
        let queued = &full["jobs"].as_array().unwrap()[2..];
        assert_eq!(queued.iter().filter(|job| job["queued"] == true).count(), 1);
        fake.release();
        fake.wait_for_runs_to_end();
        assert_eq!(fake.calls(), 3);
    });
}

#[test]
fn verification_holds_a_slot_between_the_last_packet_and_the_first_repair() {
    both_stores("master_verifying", &["Greeting", "B"], |fake| {
        fake.install_inline_skills();
        fake.stdout_of(&["master", "limit", "1", "1"]);
        fake.write_job("brief.md", "Build a greeting");
        fake.write_job("orchestrators.txt", "label=Greeting\n");
        fake.packets("new");
        let check = job::VALIDATION.replace(
            "grep -q hello out.txt",
            r#"|
      if test "${PWD##*/}" = merged && ! grep -q fixed out.txt; then
        touch "$FAKE_STATE/checking"
        while test -d "$FAKE_STATE" && ! test -f "$FAKE_STATE/go"; do sleep 0.1; done
        exit 1
      fi
      grep -q hello out.txt"#,
        );
        fake.write_packet("o1", &check);
        fake.packets("ready");
        fake.set(
            "act",
            r#"case "$SUPER_CODE_RUN" in
  1) echo hello > out.txt
     super-code check fail N1 --reason 'no notes' >/dev/null
     super-code check done >/dev/null ;;
  2) echo 'hello fixed' > out.txt ;;
  3) super-code clean plan 'Inspect the fix' --concerns review
     super-code run --tier standard --concern ergonomics,commenting 'Inspect out.txt'
     super-code clean outcome ergonomics nothing --reason 'One line of plain text'
     super-code clean outcome commenting nothing --reason 'No source files changed'
     super-code run --tier standard --concern review 'Check out.txt'
     super-code clean outcome review done --reason 'Verified the corrected greeting' ;;
esac"#,
        );
        fake.packets("start");
        fake.packets("wait");
        fake.packets("merge");
        let mut verify = fake.spawn_super_code(&["packets", "verify", "1"]);
        wait_until("the merged command holds the job", || {
            fake.path("state/checking").exists()
        });
        let view = snapshot(fake, STATUS, 1, 1);
        queued(&view, 1);
        assert_eq!(view["jobs"][0]["busy"], true);
        assert_eq!(view["jobs"][0]["active"], serde_json::json!([]));
        fake.rejects(&["master", "launch", "1", "--retry", "2"], "limit");
        assert_eq!(fake.calls(), 1);
        fake.set("go", "");
        assert!(verify.wait().unwrap().success());
        assert_eq!(fake.stdout_of(&["halt", "show"]), "");
        assert_eq!(
            fake.git("show super-code/1/result:out.txt"),
            "hello fixed\n"
        );
        snapshot(fake, STATUS, 1, 0);
    });
}

#[test]
fn an_unstarted_assignment_cannot_run_checks_in_the_main_checkout() {
    both_stores("queued_checks", &["First", "Next"], |fake| {
        fake.stdout_of(&["master", "limit", "1", "1"]);
        fake.write_job("brief.md", "Build a greeting");
        fake.write_job("orchestrators.txt", "label=Greeting\n");
        fake.packets("new");
        fake.write_packet(
            "o1",
            &job::VALIDATION.replace("grep -q hello out.txt", "touch leaked"),
        );
        fake.packets("ready");
        fake.set("hold", "");
        fake.stdout_of(&["master", "launch", "1", "--retry", "2"]);
        for command in [
            &["check", "run", "M1"][..],
            &["check", "fail", "N1", "--reason", "No notes"],
            &["check", "done"],
        ] {
            rejected(fake.in_packet("o1", command), "packets start");
        }
        assert!(!fake.project_file("leaked").exists());
        fake.release();
        fake.wait_for_runs_to_end();
        rejected(
            fake.in_packet("o1", &["run", "--tier", "small", "Write"]),
            "packets start",
        );
        let queued = report(fake, &["resume", "1"]);
        assert_eq!(queued["stage"], "confirmed");
        assert_eq!(queued["next"], "super-code packets start 1");
        fake.start_job();
        assert_eq!(fake.calls(), 2);
    });
}
