//! Provides cleanup and delivery trials, to support restart decisions so that
//! an idle job cannot masquerade as a live independent review.

use std::time::Duration;

use super::{Fake, JobField, Node, Store, VALIDATION, WatchData, assert_has, lifecycle, monitor};
use crate::support::{
    database,
    job::{commit_base, written},
};
use serde_json::Value;
use super_code::store::{NewCleanStep, NewRun};
use super_code::vendors::event::{Outcome, Status};

fn record(store: &Store, step: &str, status: &str, runs: &[i64], detail: &str) {
    store
        .set_clean_step(&NewCleanStep {
            job: "1",
            step,
            status,
            detail,
            position: 1,
            purpose: step.strip_prefix("concern:"),
            runs,
            added: None,
            removed: None,
        })
        .unwrap();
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

fn resume(fake: &Fake) -> Value {
    serde_json::from_str(&fake.stdout_of(&["resume", "1"])).unwrap()
}

#[test]
fn a_later_keep_or_assignment_reopens_the_concern_in_both_watch_views() {
    for url in std::iter::once(None)
        .chain(database::server().map(|db| Some(db.new_database("watch_inspections"))))
    {
        database::record_new_fakes_in(url.as_deref());
        let fake = written(VALIDATION);
        database::record_new_fakes_in(None);
        let store = monitor(&fake);
        store.set_job("1", JobField::Status, &"cleaning").unwrap();
        let start = |purpose: &str, parent| {
            store
                .start_run(&NewRun {
                    purpose,
                    parent,
                    step: None,
                    ..lifecycle::lead_run(fake.work().to_str().unwrap())
                })
                .unwrap()
        };
        let owner = start("code-clean-orchestration", None);
        let once = || fake.stdout_of(&["watch", "--once"]);
        let view = || WatchData::load(&store).unwrap();

        // Older projects recorded outcomes without an inspector's run number.
        record(
            &store,
            "concern:review",
            "not-applicable",
            &[],
            "Short plan",
        );
        assert_eq!(resume(&fake)["review"], "not-applicable");
        assert!(once().contains("concerns=review:not-applicable"));
        let critic = start("tier-standard", Some(owner));
        record(
            &store,
            "inspection:review",
            "started",
            &[critic],
            "validated",
        );
        let active = resume(&fake);
        assert_eq!(active["status"], "reviewing");
        assert!(active["review"].is_null());
        assert!(!once().contains("review:not-applicable"));
        complete(&store, critic);
        record(&store, "concern:review", "done", &[critic], "Checked");
        assert_eq!(view().job("1").unwrap().outcomes, ["review done"]);
        assert!(once().contains("concerns=review:done"));

        record(&store, "keep-1", "committed", &[], "Update the opening");
        let pending = resume(&fake);
        assert_eq!(pending["status"], "review_pending");
        assert!(pending["review"].is_null());
        let data = view();
        assert!(data.job("1").unwrap().outcomes.is_empty());
        assert!(
            data.facts(&Node::Run(owner))
                .contains(&("concerns", "none recorded yet".into()))
        );
        assert_has(&once(), &["job_status=review_pending", "concerns=-"]);
        assert!(store.clean_steps("1").unwrap().iter().any(|step| {
            step.step == "concern:review" && step.runs == [critic] && step.status == "done"
        }));

        let replacement = start("tier-standard", Some(owner));
        record(
            &store,
            "inspection:review",
            "started",
            &[replacement],
            "keep-1",
        );
        assert_eq!(resume(&fake)["status"], "reviewing");
        assert!(!once().contains("review:done"));
        complete(&store, replacement);
        record(
            &store,
            "concern:review",
            "nothing",
            &[replacement],
            "Rechecked",
        );
        assert_eq!(resume(&fake)["workflow"], "deliver");
        assert!(once().contains("concerns=review:nothing"));
        complete(&store, owner);
    }
}

#[test]
fn replacing_an_inspector_hides_a_pass_but_preserves_a_recorded_shortfall() {
    let fake = written(VALIDATION);
    let store = monitor(&fake);
    store.set_job("1", JobField::Status, &"cleaning").unwrap();
    let outcomes = || {
        WatchData::load(&store)
            .unwrap()
            .job("1")
            .unwrap()
            .outcomes
            .clone()
    };
    record(
        &store,
        "inspection:commenting",
        "started",
        &[2],
        "validated",
    );
    record(&store, "concern:commenting", "nothing", &[2], "Clear");
    assert_eq!(outcomes(), ["commenting nothing"]);
    record(
        &store,
        "inspection:commenting",
        "started",
        &[3],
        "validated",
    );
    assert!(outcomes().is_empty());
    record(
        &store,
        "concern:commenting",
        "not-done",
        &[],
        "Still needs work",
    );
    assert_eq!(outcomes(), ["commenting not-done"]);
}

#[test]
fn an_idle_cleanup_without_a_prepare_receipt_needs_delivery_preparation() {
    let fake = written(VALIDATION);
    let store = monitor(&fake);
    store.set_job("1", JobField::Status, &"cleaning").unwrap();
    let view = || WatchData::load(&store).unwrap();
    let once = || fake.stdout_of(&["watch", "--once"]);
    let node = Node::Job("1".into());
    assert_eq!(resume(&fake)["status"], "clean_pending");
    assert_has(
        &once(),
        &["job=1 status=clean_pending", "super-code clean 1"],
    );
    let run = store
        .start_run(&NewRun {
            purpose: "code-clean-orchestration",
            step: None,
            ..lifecycle::lead_run(fake.work().to_str().unwrap())
        })
        .unwrap();
    assert_eq!(view().row_text(&node).unwrap().state, "cleaning");
    assert_has(&once(), &["job_status=cleaning"]);
    let reviewer = store
        .start_run(&NewRun {
            purpose: "tier-standard",
            role: Some("critic"),
            step: None,
            parent: Some(run),
            ..lifecycle::lead_run(fake.work().to_str().unwrap())
        })
        .unwrap();
    // A critic can be helping any concern. Only a recorded review counts.
    assert_eq!(view().row_text(&node).unwrap().state, "cleaning");
    record(
        &store,
        "inspection:review",
        "started",
        &[reviewer],
        "validated",
    );
    assert_eq!(view().row_text(&node).unwrap().state, "reviewing");
    assert_eq!(resume(&fake)["review_run"], reviewer);
    assert_has(&once(), &["job_status=reviewing"]);
    complete(&store, reviewer);
    assert_eq!(resume(&fake)["status"], "review_pending");
    assert!(!once().contains("super-code clean 1"));
    record(
        &store,
        "concern:review",
        "done",
        &[reviewer],
        "Independent review found no issues",
    );
    assert_eq!(view().row_text(&node).unwrap().state, "to deliver");
    assert_eq!(resume(&fake)["workflow"], "deliver");
    complete(&store, run);
    // Existing jobs have a completed orchestrator and review but no persisted
    // failure. An interrupted handoff leaves exactly the same records.
    record(&store, "orchestrate", "ended", &[run], "it ended");
    let job = resume(&fake);
    assert_eq!(job["recorded_status"], "cleaning");
    assert_eq!(job["status"], "delivery_pending");
    assert_eq!(job["workflow"], "deliver");
    assert_eq!(job["next"], "super-code clean 1");
    assert_eq!(job["review"], "done");
    let idle = view();
    assert!(!idle.is_live(&node));
    assert_eq!(idle.row_text(&node).unwrap().state, "to deliver");
    assert!(
        idle.facts(&node)
            .contains(&("resume", "super-code clean 1".into()))
    );
    assert_has(
        &once(),
        &[
            "job=1 status=delivery_pending",
            "review=done",
            "workflow=deliver",
            "recorded_status=cleaning",
            "super-code clean 1",
        ],
    );
    let folder = std::fs::File::open(fake.job_file("")).unwrap();
    folder.try_lock().unwrap();
    assert_eq!(resume(&fake)["status"], "busy");
    assert!(!once().contains("super-code clean 1"));
    assert!(
        !view()
            .facts(&node)
            .iter()
            .any(|(label, _)| *label == "resume")
    );
    drop(folder);
    store
        .set_job("1", JobField::Status, &"awaiting_delivery")
        .unwrap();
    assert_eq!(resume(&fake)["stage"], "deliver");
    assert_has(
        &once(),
        &[
            "job=1 status=awaiting_delivery",
            "super-code packets finish 1",
        ],
    );
    store.set_job("1", JobField::Status, &"finished").unwrap();
    assert!(once().is_empty());
}

#[test]
fn delivery_failure_is_actionable_until_the_master_holds_it_or_delivery_succeeds() {
    let fake = Fake::without_vendor();
    commit_base(&fake);
    fake.stdout_of(&["master", "start", "Build a release"]);
    fake.stdout_of(&["master", "add", "1", "CLI", "Build CLI"]);
    let store = monitor(&fake);
    store.set_job("1", JobField::Status, &"cleaning").unwrap();
    record(&store, "orchestrate", "ended", &[], "it ended");
    record(
        &store,
        "prepare-error",
        "failed",
        &[],
        "Cannot replay the checked change",
    );
    let once = || fake.stdout_of(&["watch", "--once"]);
    let status =
        || -> Value { serde_json::from_str(&fake.stdout_of(&["master", "status", "1"])).unwrap() };
    let snapshot = status();
    assert_eq!(snapshot["state"], "attention");
    assert_eq!(snapshot["active_jobs"], 0);
    let job = &snapshot["jobs"][0];
    assert_eq!(job["status"], "delivery_failed");
    assert_eq!(job["next"], "super-code clean 1");
    assert_eq!(job["delivery_error"], "Cannot replay the checked change");
    assert_has(
        &once(),
        &[
            "job=1 status=delivery_failed",
            "Cannot replay",
            "super-code clean 1",
        ],
    );
    let hold = |stop| {
        store
            .set_master_stop(&store.master(1).unwrap().unwrap(), stop)
            .unwrap()
    };
    hold(true);
    assert_eq!(status()["jobs"][0]["status"], "stopped");
    assert!(!once().contains("super-code clean 1"));
    hold(false);
    fake.refused(&["halt", "raise", "test-halt", "Check delivery"], 3);
    assert_eq!(status()["jobs"][0]["next"], "super-code halt show");
    assert!(!once().contains("super-code clean 1"));
    store.set_job("1", JobField::Status, &"finished").unwrap();
    assert_eq!(status()["jobs"][0]["status"], "finished");
    assert!(!once().contains("delivery_failed"));
}
