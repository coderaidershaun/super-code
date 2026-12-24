//! Provides trials of agents exiting after acceptance, to support watch
//! so that a finished job never appears to be building.

use std::time::Duration;

use serde_json::Value;
use super_code::store::{NewRun, PacketField};
use super_code::vendors::event::{Outcome, Status};

use super::{Fake, JobField, Node, Store, VALIDATION, WatchData, assert_has, monitor};
use crate::support::job::{commit_base, written};

// Keep the recorder in this process so the stop cannot race the observation.
pub(super) fn lead_run(root: &str) -> super_code::store::NewRun<'_> {
    super_code::store::NewRun {
        purpose: "code-lead",
        label: Some("Design CLI"),
        config: "default",
        config_file: "config-default.yaml",
        overridden: None,
        skills: &[],
        skills_version: None,
        vendor: "codex",
        model: "test",
        effort: "high",
        inexact: None,
        prompt: "Plan",
        cwd: root,
        command: &[],
        session: None,
        resumed_from: None,
        parent: None,
        step: Some("plan"),
        skills_from: "config",
        role: None,
        why: None,
        job: Some("1"),
        packet: None,
    }
}

fn complete(store: &Store, run: i64) {
    store
        .finish_run(
            run,
            Status::Completed,
            Some(0),
            Duration::ZERO,
            &Outcome::default(),
        )
        .unwrap();
}

#[test]
fn a_lead_can_finish_delivery_before_its_process_exits() {
    let fake = Fake::without_vendor();
    commit_base(&fake);
    fake.stdout_of(&["master", "start", "Build release"]);
    fake.stdout_of(&["master", "add", "1", "Design CLI", "Build CLI"]);
    let store = monitor(&fake);
    let lead = store
        .start_run(&lead_run(fake.work().to_str().unwrap()))
        .unwrap();
    let snapshot = || -> Value {
        serde_json::from_str(&fake.stdout_of(&["master", "wait", "1", "--timeout", "0"])).unwrap()
    };
    for phase in ["awaiting_delivery", "finished"] {
        store.set_job("1", JobField::Status, &phase).unwrap();
        let view = snapshot();
        let job = &view["jobs"][0];
        assert_eq!(job["recorded_status"], phase);
        assert_eq!(job["status"], "wrapping_up");
        assert_eq!(job["stage"], "wrapping_up");
        assert_eq!(view["state"], "wrapping_up");
        assert_eq!(view["reason"], "timeout");
        assert_eq!(view["active_jobs"], 1);
        assert_eq!(job["active"][0], lead);
        assert_eq!(job["next"], "super-code master wait 1 --job 1");
        let data = WatchData::load(&store).unwrap();
        assert_eq!(
            data.job("1").unwrap().status.as_deref(),
            Some("wrapping_up")
        );
        assert_eq!(data.run(lead).unwrap().status, "running");
        for node in [Node::Master(1), Node::Job("1".into()), Node::Run(lead)] {
            let row = data.row_text(&node).unwrap();
            assert_eq!(row.state, "wrapping_up");
            assert!(!row.is_live && !data.is_live(&node));
        }
        assert_has(
            &fake.stdout_of(&["watch", "--once"]),
            &[
                " status=wrapping_up ",
                "job_status=wrapping_up",
                &format!("job_recorded_status={phase}"),
                " recorded_status=running",
            ],
        );
    }
    // Keep a live process in the vendor slot after the recorder disappears.
    assert_eq!(
        fake.query::<i64>("UPDATE run SET vendor_pid=recorder_pid, recorder_pid=0 RETURNING id"),
        [lead]
    );
    let lost = snapshot();
    assert_eq!(lost["state"], "orphaned");
    assert_eq!(lost["reason"], "attention");
    assert_eq!(lost["jobs"][0]["stage"], "orphaned");
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &[" status=orphaned ", "recorder=missing"],
    );
    store
        .set_master_stop(&store.master(1).unwrap().unwrap(), true)
        .unwrap();
    assert_eq!(snapshot()["jobs"][0]["status"], "stopping");
    complete(&store, lead);
    assert_eq!(snapshot()["jobs"][0]["status"], "finished");
    store
        .set_master_stop(&store.master(1).unwrap().unwrap(), false)
        .unwrap();
    assert_eq!(snapshot()["state"], "finished");
    assert!(fake.stdout_of(&["watch", "--once"]).is_empty());
    assert!(
        !WatchData::load(&store)
            .unwrap()
            .is_live(&Node::Job("1".into()))
    );
}

#[test]
fn a_standalone_packet_can_finish_before_its_orchestrator_exits() {
    let fake = written(VALIDATION);
    let store = monitor(&fake);
    let run = store
        .start_run(&NewRun {
            packet: Some("o1"),
            purpose: "code-orchestration",
            step: None,
            ..lead_run(fake.work().to_str().unwrap())
        })
        .unwrap();
    store.set_job("1", JobField::Status, &"running").unwrap();
    for (id, status) in [("o1", "done"), ("o2", "done_with_shortfalls")] {
        store
            .set_packet("1", id, PacketField::Status, &status)
            .unwrap();
    }
    let resume = || -> Value { serde_json::from_str(&fake.stdout_of(&["resume", "1"])).unwrap() };
    assert_eq!(resume()["stage"], "wrapping_up");
    assert_eq!(resume()["status"], "wrapping_up");
    fake.rejects(&["packets", "wait", "1", "--timeout", "0"], "wrapping up");
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &[
            "status=wrapping_up",
            "packet_status=done",
            "job_status=wrapping_up",
        ],
    );
    store
        .set_packet("1", "o1", PacketField::RunId, &run)
        .unwrap();
    std::fs::remove_file(fake.job_file("o1/validation.yaml")).unwrap();
    let missing = fake.stdout_of(&["watch", "--once"]);
    assert!(missing.contains("validation=missing") && !missing.contains("musts="));
    complete(&store, run);
    assert_eq!(resume()["stage"], "collect");
    assert_eq!(resume()["status"], "ended");
    store.set_job("1", JobField::Status, &"finished").unwrap();
    let lead = store
        .start_run(&lead_run(fake.work().to_str().unwrap()))
        .unwrap();
    assert_eq!(resume()["status"], "wrapping_up");
    assert_eq!(resume()["next"], "super-code sessions 1");
    assert!(
        fake.stdout_of(&["watch", "--once"])
            .contains("job_status=wrapping_up")
    );
    complete(&store, lead);
    assert_eq!(resume()["stage"], "finished");
    let folder = std::fs::File::open(fake.job_file("")).unwrap();
    folder.try_lock().unwrap();
    assert!(
        fake.stdout_of(&["watch", "--once"])
            .contains("job=1 status=busy")
    );
    drop(folder);
    assert!(fake.stdout_of(&["watch", "--once"]).is_empty());
}

#[test]
fn idle_siblings_and_active_helpers_do_not_change_an_accepted_packets_outcome() {
    let fake = written(VALIDATION);
    let store = monitor(&fake);
    let root = fake.work();
    let cwd = root.to_str().unwrap();
    let owner = store
        .start_run(&NewRun {
            packet: Some("o1"),
            purpose: "code-orchestration",
            step: None,
            ..lead_run(cwd)
        })
        .unwrap();
    store.set_job("1", JobField::Status, &"running").unwrap();
    store
        .set_packet("1", "o1", PacketField::Status, &"done")
        .unwrap();
    store
        .set_packet("1", "o2", PacketField::Status, &"paused")
        .unwrap();
    let resume = || -> Value { serde_json::from_str(&fake.stdout_of(&["resume", "1"])).unwrap() };
    assert_eq!(resume()["stage"], "wrapping_up");
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &["job_status=wrapping_up", "packets=o2:paused"],
    );
    store
        .set_packet("1", "o2", PacketField::Status, &"done")
        .unwrap();
    let helper = store
        .start_run(&NewRun {
            purpose: "tier-standard",
            step: Some("helper"),
            ..lead_run(cwd)
        })
        .unwrap();
    for phase in ["running", "awaiting_delivery"] {
        store.set_job("1", JobField::Status, &phase).unwrap();
        let data = WatchData::load(&store).unwrap();
        assert_eq!(
            data.row_text(&Node::Run(owner)).unwrap().state,
            "wrapping_up"
        );
        assert_eq!(data.row_text(&Node::Run(helper)).unwrap().state, "running");
        assert!(data.is_live(&Node::Job("1".into())));
        assert_ne!(resume()["stage"], "wrapping_up");
    }
    complete(&store, owner);
    fake.query::<i64>("UPDATE run SET interruption='database' WHERE status='running' RETURNING id");
    assert_eq!(resume()["stage"], "pausing");
    assert_has(
        &fake.stdout_of(&["watch", "--once"]),
        &[
            " status=pausing ",
            "job_status=pausing",
            "step=helper",
            "interruption=database",
        ],
    );
    complete(&store, helper);
}

#[test]
fn an_unreadable_job_cannot_hide_a_halt() {
    use std::os::unix::fs::PermissionsExt;
    let fake = written(VALIDATION);
    let store = monitor(&fake);
    store.set_job("1", JobField::Status, &"finished").unwrap();
    fake.refused(&["halt", "raise", "trial", "Keep this visible"], 3);
    let folder = fake.job_file("");
    let original = folder.metadata().unwrap().permissions();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
    let inaccessible = std::fs::File::open(&folder).is_err();
    let watch = fake.command(&["watch", "--once"]).output().unwrap();
    std::fs::set_permissions(folder, original).unwrap();
    assert!(watch.status.success());
    let lines = String::from_utf8(watch.stdout).unwrap();
    assert!(lines.starts_with("HALT halt=trial"));
    if inaccessible {
        assert!(lines.contains("job=1 status=unavailable"));
    }
}
