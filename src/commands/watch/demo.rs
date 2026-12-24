//! Provides a credit-free walkthrough of the watch screens, to support a demo
//! of a mixed-vendor job so that no checkout, store or account is needed.

use super::data::{Decided, Details, JobData, PacketData, WatchData};
use super::nav::Key;
use super::workflow::STEPS;
use crate::commands::decision::step;
use crate::commands::profile::Lead;
use crate::store::RunRecord;

pub(super) const BUILD: usize = 3;
const REQUEST: &str = "Count words from standard input and test Unicode.";

pub(super) fn next(current: usize, key: Key) -> Option<usize> {
    match key {
        Key::PreviousStage => Some(current.saturating_sub(1)),
        Key::NextStage => Some((current + 1).min(STEPS.len())),
        _ => None,
    }
}

/// A static tour for a pipe, without terminal escapes or invented live activity.
pub(super) fn plain() -> String {
    let mut text = format!("Super Code · offline demo\nJob 1 · {REQUEST}\n\n");
    for (i, (name, sentence)) in STEPS.iter().enumerate() {
        let number = i + 1;
        text.push_str(&format!("{number}  {name:<8} {sentence}\n"));
    }
    text.push_str("\nOn a terminal, press n or p to change stage and Enter to explore agents.\n");
    text
}

/// Example records mirror the Python CLI walkthrough. They are built in
/// memory and go through the same navigation and rendering as real records.
pub(super) fn sample(done: usize) -> WatchData {
    let mut runs = Vec::new();
    let mut add = |stage, purpose, label, parent, step: Option<&str>| {
        if done >= stage {
            let id = i64::try_from(runs.len() + 1).unwrap_or_default();
            let live = (done == stage && step != Some(step::FIT_PROMPT))
                || (done == 7 && purpose == "code-clean-orchestration");
            let mut run = example(id, purpose, label, live);
            run.parent = parent;
            run.step = step.map(str::to_owned);
            runs.push(run);
        }
    };
    add(
        0,
        "system-1",
        "Clarify the goal",
        None,
        Some(step::FIT_REQUEST),
    );
    add(
        1,
        "system-1",
        "Group related changes",
        None,
        Some(step::COUNT_ORCHESTRATORS),
    );
    add(
        2,
        "system-1",
        "Check the task brief",
        None,
        Some(step::FIT_JOB),
    );
    add(BUILD, "code-orchestration", "Word counter", None, None);
    add(
        BUILD,
        "system-1",
        "Check the worker brief",
        Some(4),
        Some(step::FIT_PROMPT),
    );
    add(BUILD, "tier-standard", "CLI and tests", Some(4), None);
    add(5, "git-commit", "Name the change", None, Some("git-commit"));
    add(
        6,
        "code-clean-orchestration",
        "Clean up the change",
        None,
        None,
    );
    add(6, "tier-standard", "Names and comments", Some(8), None);
    add(7, "tier-standard", "Check edge cases", Some(8), None);
    runs.reverse();
    let status = match done {
        0..=2 => "written",
        3 => "running",
        4 => "ended",
        5 => "merged",
        6 => "cleaning",
        7 => "reviewing",
        8 => "awaiting_delivery",
        _ => "finished",
    };
    let job = JobData {
        id: "1".into(),
        status: Some(status.into()),
        request: Some(REQUEST.into()),
        said: None,
        base: None,
        stop_reason: None,
        packets: if done >= BUILD {
            vec![packet(done > BUILD)]
        } else {
            Vec::new()
        },
        plan: (done >= 6)
            .then(|| "Check names, simplicity and comments before independent review.".into()),
        outcomes: match done {
            0..=6 => Vec::new(),
            7 => vec!["ergonomics nothing".into(), "commenting nothing".into()],
            _ => vec![
                "ergonomics nothing".into(),
                "commenting nothing".into(),
                "review done".into(),
            ],
        },
        policy_hash: None,
    };
    let mut data = WatchData::new(runs, vec![job], Vec::new(), String::new());
    data.demo = Some(done);
    if done == BUILD {
        let report = data.activity.reports.entry(6).or_default();
        for (kind, excerpt) in [
            ("tool_call", "Read"),
            ("text", "Checking how Unicode spaces affect word counts."),
            ("text", "The counter now reads standard input."),
        ] {
            report.include(crate::store::watch::Update {
                run: 6,
                at: "2026-11-10T09:05:00.000Z".into(),
                kind: kind.into(),
                tool_id: None,
                excerpt: Some(excerpt.into()),
            });
        }
    }
    data.details.insert(
        "1".into(),
        Details {
            brief: done >= 1,
            planned: done >= 2,
            delivered: (done == STEPS.len()).then(|| "merged".into()),
            lead: Some(Lead {
                session_id: None,
                vendor: "codex".into(),
                model: Some("gpt-6.2-sol".into()),
                effort: Some("high".into()),
                skills: vec!["agent-prompt-validation".into()],
            }),
            ..Details::default()
        },
    );
    data
}

fn packet(passed: bool) -> PacketData {
    PacketData {
        id: "o1".into(),
        validation_issue: None,
        label: "Word counter".into(),
        status: if passed { "done" } else { "running" }.into(),
        pattern: Some("freehand".into()),
        decided: Some(Decided {
            tag: "freehand".into(),
            reasons: "freehand: one small feature".into(),
            by_step: "freehand by step 4: one bounded outcome".into(),
            adds: "none".into(),
            reason: "One worker owns both Python files.".into(),
        }),
        run: Some(4),
        musts: Some((if passed { 2 } else { 0 }, 2)),
        checks: ["M1", "M2"]
            .map(|name| format!("{name} must {}", if passed { "pass" } else { "none yet" }))
            .into(),
        round: 0,
        step_ups: Vec::new(),
    }
}

fn example(id: i64, purpose: &str, label: &str, live: bool) -> RunRecord {
    let (vendor, model, effort) = match purpose {
        "code-orchestration" => ("codex", "gpt-6.2-sol", "medium"),
        "code-clean-orchestration" => ("agy", "gemini-4-neon", "medium"),
        "tier-standard" => ("agy", "gemini-4-hydrogen", "medium"),
        _ => ("codex", "gpt-6-luna", "high"),
    };
    let skills = match id {
        6 => vec!["code-comments".into(), "test-tdd".into()],
        7 => vec!["git-commit".into()],
        9 => vec![
            "code-names-and-types".into(),
            "code-simplicity".into(),
            "code-comments".into(),
        ],
        _ => Vec::new(),
    };
    let seconds = if id == 4 { 52 } else { id * 3 };
    RunRecord {
        run: id,
        purpose: purpose.into(),
        label: Some(label.into()),
        vendor: vendor.into(),
        model: model.into(),
        effort: effort.into(),
        config: "codex-agy".into(),
        config_file: "config-codex-agy.yaml".into(),
        status: if live { "running" } else { "completed" }.into(),
        interruption: None,
        skills,
        skills_version: None,
        skills_from: Some(
            match id {
                6 => "caller",
                9 => "concern:ergonomics,commenting",
                10 => "concern:review",
                _ => "config",
            }
            .into(),
        ),
        skills_read: if id == 6 {
            vec!["code-comments/SKILL.md".into()]
        } else {
            Vec::new()
        },
        parent: None,
        step: None,
        inexact: None,
        overridden: None,
        model_reported: None,
        session_id: Some(format!("example-session-{id}")),
        native_session_ids: Vec::new(),
        resumed_from: None,
        started_at: format!("10:0{}", id.min(8)),
        ended_at: None,
        elapsed_ms: seconds * 1000,
        duration_ms: (!live).then_some(seconds * 1000),
        exit_code: (!live).then_some(0),
        cost_usd: None,
        tokens_input: Some(1250 * id),
        tokens_output: Some(120 * id),
        tokens_cache_read: Some(1000 * id),
        tokens_cache_write: None,
        tokens_reasoning: None,
        tokens_from: Some(if live { "turns" } else { "end" }.into()),
        job: Some("1".into()),
        packet: (3..=6).contains(&id).then(|| "o1".into()),
        role: (id == 10).then(|| "critic".into()),
        why: (id == 6).then(|| "Count words and test empty, mixed and Unicode input.".into()),
        cwd: "example/word-counter".into(),
        command: Vec::new(),
        prompt: String::new(),
        recorder_pid: 0,
        final_message: (!live).then(|| {
            match id {
                2 => r#"{"orchestrators":[{"label":"Word counter"}]}"#,
                4 | 6 | 10 => "All seven tests passed, including Unicode whitespace.",
                7 => r#"{"subject":"Count words from standard input"}"#,
                8 => "The review found no required changes.",
                9 => "The function names match the CLI and both files have opening comments.",
                _ => r#"{"improve":false,"reasons":[]}"#,
            }
            .into()
        }),
    }
}
