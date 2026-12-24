//! Provides orphaned validation trials, to support same-checkout recovery so that
//! an earlier check cannot overwrite the resumed owner's work.

use std::fs::{self, File};

use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process, test_kill_process_group};

use super::{Fake, VALIDATION, WAIT, assert_has, commit_base, project, wait_until};
use crate::support::{job, stdout};

fn validation() -> String {
    VALIDATION.replace(
        "grep -q hello out.txt",
        r#"|
      if test -f "$FAKE_STATE/stall"; then
        trap '' TERM
        echo $$ > "$FAKE_STATE/shell"
        while test -d "$FAKE_STATE" && ! test -f "$FAKE_STATE/release"; do sleep 0.1; done
        echo stale > out.txt
        echo stale > "$FAKE_STATE/late"
      fi
      grep -q hello out.txt"#,
    )
}

fn started(fake: &Fake) -> Pid {
    wait_until("validation shell starts", || {
        fs::read_to_string(fake.path("state/shell")).is_ok_and(|pid| !pid.trim().is_empty())
    });
    Pid::from_raw(fake.read_state("shell").trim().parse().unwrap()).unwrap()
}

#[test]
fn a_paused_owner_cannot_leave_a_check_writing_after_recovery() {
    let fake = project();
    fake.write_job("orchestrators.txt", "label=Greeting\n");
    fake.packets("new");
    fake.write_packet("o1", &validation());
    fake.packets("ready");
    commit_base(&fake);
    fake.set("stall", "");
    fake.set(
        "act",
        r#"case "$SUPER_CODE_RUN" in
  1) super-code check run > "$FAKE_STATE/checked" ;;
  2) echo replacement > out.txt ;;
esac"#,
    );
    fake.packets("start");
    let shell = started(&fake);
    let mut pause = fake.super_code(&["pause", "database"]);
    pause.env("SUPER_CODE_RUN", "1");
    stdout(pause);
    assert_has(
        &fake.stdout_of(WAIT),
        &["o1 status=paused", "interruption=database"],
    );
    assert_eq!(test_kill_process_group(shell), Err(Errno::SRCH));
    assert_eq!(fake.query::<i64>("SELECT COUNT(*) FROM check_record"), [0]);
    let resumed = fake.start_job();
    assert_eq!(fake.record("2")["resumed_from"], 1);
    fake.set("release", "");
    assert_eq!(
        fs::read_to_string(resumed[0].1.join("out.txt")).unwrap(),
        "replacement\n"
    );
    assert!(!fake.path("state/late").exists());
}

#[test]
fn a_killed_validator_drains_its_group_before_releasing_the_lock() {
    for merged in [false, true] {
        let (fake, folder, mut command) = if merged {
            let fake = job::merged(&validation(), &[]);
            let command = fake.command(&["packets", "verify", "1"]);
            let folder = fake.job_file("");
            (fake, folder, command)
        } else {
            let fake = job::ready(&validation());
            let mut command = fake.command(&["check", "run"]);
            let folder = fake.job_file("o1");
            command.env("SUPER_CODE_PACKET", &folder);
            (fake, folder, command)
        };
        fake.set("stall", "");
        let mut caller = command.spawn().unwrap();
        let shell = started(&fake);
        let lock = File::open(folder).unwrap();
        assert!(matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)));
        caller.kill().unwrap();
        caller.wait().unwrap();
        wait_until("the orphaned check releases the directory", || {
            lock.try_lock().is_ok()
        });
        assert_eq!(test_kill_process_group(shell), Err(Errno::SRCH));
        assert!(!fake.path("state/late").exists());
    }
}

#[test]
fn a_successful_check_reaps_background_tools_and_keeps_both_streams() {
    let fake = job::ready(&VALIDATION.replace(
        "grep -q hello out.txt",
        r#"|
      (trap '' TERM; sleep 30) >/dev/null 2>&1 &
      echo $! > "$FAKE_STATE/background"
      echo first
      echo second >&2
      exit 7
    expect: {exit: 7, output_has: [first, second]}"#,
    ));
    let result = stdout(fake.in_packet("o1", &["check", "run"]));
    assert_has(&result, &["M1 pass"]);
    let child = Pid::from_raw(fake.read_state("background").trim().parse().unwrap()).unwrap();
    assert_eq!(test_kill_process(child), Err(Errno::SRCH));
}

#[test]
fn a_kill_between_repairs_preserves_the_remaining_rounds() {
    let fake = job::merged(
        &VALIDATION.replace(
            "grep -q hello out.txt",
            r#"|
      if test "${PWD##*/}" = merged; then
        if test -f "$FAKE_STATE/repaired" && ! test -f "$FAKE_STATE/go"; then
          echo $$ > "$FAKE_STATE/shell"
          while test -d "$FAKE_STATE" && ! test -f "$FAKE_STATE/go"; do sleep 0.1; done
        fi
        exit 1
      fi
      grep -q hello out.txt"#,
        ),
        &[],
    );
    fake.set("act", r#"touch "$FAKE_STATE/repaired""#);
    let mut first = fake.spawn_super_code(&["packets", "verify", "1"]);
    let shell = started(&fake);
    first.kill().unwrap();
    first.wait().unwrap();
    let lock = File::open(fake.job_file("")).unwrap();
    wait_until("verification releases the checkout", || {
        lock.try_lock().is_ok()
    });
    assert_eq!(test_kill_process_group(shell), Err(Errno::SRCH));
    drop(lock);
    assert_eq!(fake.calls(), 3);
    fake.set("go", "");
    fake.super_code(&["packets", "verify", "1"])
        .assert()
        .code(1);
    assert_eq!(fake.calls(), 6);
    assert!(fake.job_file("verify/fix-4.md").is_file());
    assert!(!fake.job_file("verify/repairs.json").exists());
}

#[test]
fn a_repair_worker_resumed_from_the_host_closes_its_original_pause() {
    let check = VALIDATION.replace(
        "grep -q hello out.txt",
        r#"|
      if test "${PWD##*/}" = merged; then grep -q fixed out.txt; else grep -q hello out.txt; fi"#,
    );
    let fake = job::merged(&check, &[]);
    fake.set(
        "act",
        r#"case "$SUPER_CODE_RUN" in
  3) super-code run --tier small 'Repair' > "$FAKE_STATE/worker" 2>&1 ;;
  4) super-code pause database ;;
  5) echo 'hello fixed' > out.txt ;;
esac"#,
    );
    let verify = &["packets", "verify", "1"];
    fake.super_code(verify).assert().failure();
    assert_eq!(fake.record("4")["interruption"], "database");
    fake.stdout_of(&["run", "--resume", "4", "--summary"]);
    assert_eq!(fake.record("5")["resumed_from"], 4);
    assert!(fake.record("5")["parent"].is_null());
    fake.stdout_of(verify);
    assert_eq!(
        fake.git("show super-code/1/result:out.txt"),
        "hello fixed\n"
    );
    let sessions = crate::support::events(&fake.stdout_of(&["sessions", "1"]));
    assert_eq!(
        sessions.iter().filter(|run| run["step"] == "mend").count(),
        1
    );
}
