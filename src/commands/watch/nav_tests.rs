//! Provides the tests of `super-code watch`'s live tree, to support a screen no
//! command-line test can drive so that where each run hangs, what it is called and
//! how the keys move are checked with no terminal: an interactive view is the one
//! part of the binary an outer test cannot reach without a pseudo-terminal.

use super::*;
use crate::commands::watch::data::{JobData, WatchData};
use crate::commands::watch::view::RowText;
use crate::store::RunRecord;

/// A run of `purpose` with a label, the run that started it, and its job.
pub(super) fn run(id: i64, purpose: &str, parent: Option<i64>, job: Option<&str>) -> RunRecord {
    RunRecord {
        run: id,
        purpose: purpose.to_owned(),
        label: Some(format!("{purpose} {id}")),
        status: "completed".to_owned(),
        vendor: "claude".to_owned(),
        model: "haiku".to_owned(),
        effort: "low".to_owned(),
        config: "default".to_owned(),
        config_file: "config-default.yaml".to_owned(),
        overridden: None,
        skills: Vec::new(),
        skills_version: None,
        inexact: None,
        model_reported: Some("claude-haiku-5-5".to_owned()),
        session_id: None,
        resumed_from: None,
        exit_code: Some(0),
        started_at: "2026-12-08T10:00:00.000Z".to_owned(),
        ended_at: None,
        duration_ms: Some(41_000),
        elapsed_ms: 41_000,
        tokens_input: None,
        tokens_output: None,
        tokens_cache_read: None,
        tokens_cache_write: None,
        tokens_reasoning: None,
        tokens_from: None,
        cost_usd: None,
        cwd: "/work".to_owned(),
        command: Vec::new(),
        prompt: String::new(),
        final_message: None,
        parent,
        recorder_pid: 0,
        job: job.map(str::to_owned),
        packet: None,
        skills_read: Vec::new(),
        step: None,
        skills_from: None,
        role: None,
        why: None,
    }
}

pub(super) fn job(id: &str) -> JobData {
    JobData {
        plan: None,
        outcomes: Vec::new(),
        id: id.to_owned(),
        status: Some("running".to_owned()),
        request: Some("Add a --json flag to show.".to_owned()),
        said: None,
        base: None,
        stop_reason: None,
        packets: Vec::new(),
        policy_hash: None,
    }
}

fn counted(mut run: RunRecord, output: i64, from: &str, status: &str) -> RunRecord {
    run.tokens_input = Some(10);
    run.tokens_output = Some(output);
    run.tokens_cache_read = Some(1_000);
    run.tokens_cache_write = Some(0);
    run.tokens_from = Some(from.to_owned());
    run.status = status.to_owned();
    run
}

/// Job 1: a request check, an orchestrator that started a worker, which
/// started a helper, and a clean-up. Run 7 started on its own, outside any job.
pub(super) fn sample() -> WatchData {
    let mut worker = run(4, "freehand", Some(3), Some("1"));
    worker.skills = ["code-essentials-kit", "test-tdd", "code-simplicity"]
        .map(str::to_owned)
        .to_vec();
    worker.skills_read = vec!["test-tdd/SKILL.md".to_owned()];
    let mut clean = run(6, "code-clean-orchestration", None, Some("1"));
    clean.skills = vec!["audit-smells-kit".to_owned()];
    clean.skills_read = vec!["audit-smells-kit/SKILL.md".to_owned()];
    let runs = vec![
        run(7, "freehand", None, None),
        clean,
        counted(
            run(5, "freehand", Some(4), Some("1")),
            500,
            "turns",
            "running",
        ),
        counted(worker, 200, "end", "completed"),
        run(3, "code-orchestration", None, Some("1")),
        run(2, "system-1", None, Some("1")),
    ];
    WatchData::new(
        runs,
        vec![job("1")],
        Vec::new(),
        "/project/.super-code/runs.db".to_owned(),
    )
}

fn shown(data: &WatchData, at: Option<&Node>) -> Vec<(Node, usize)> {
    data.rows(at)
        .into_iter()
        .map(|row| (row.node, row.indent))
        .collect()
}

/// Kept as a unit test: where each run hangs in the tree, what it is called and
/// how the keys move through it are state of an interactive view that no
/// command-line test reaches without a pseudo-terminal.
#[test]
fn the_tree_hangs_names_and_counts_each_run_and_the_keys_move_through_it() {
    let data = sample();

    // Where each run hangs: under the run that started it, else its job, else home.
    assert_eq!(
        shown(&data, None),
        [(Node::Run(7), 0), (Node::Job("1".into()), 0)],
        "home holds the run outside any job, then the job"
    );
    assert_eq!(
        shown(&data, Some(&Node::Job("1".into()))),
        [
            (Node::Run(2), 0),
            (Node::Run(3), 0),
            (Node::Run(4), 1),
            (Node::Run(5), 2),
            (Node::Run(6), 0),
        ],
        "the job holds its runs, each under the run that started it"
    );
    assert_eq!(
        data.trail(&Node::Run(5)),
        [
            Node::Job("1".into()),
            Node::Run(3),
            Node::Run(4),
            Node::Run(5)
        ],
        "the trail of a helper runs from its job"
    );

    // What each run is called.
    let kind = |id| data.kind(&Node::Run(id));
    assert_eq!(
        [kind(2), kind(3), kind(4), kind(5), kind(6), kind(7)],
        [
            Kind::Decision,
            Kind::Orchestrator,
            Kind::Worker,
            Kind::Helper,
            Kind::CleanUp,
            Kind::Agent
        ],
        "the kind of each run"
    );

    // A parent out of view, a run its own parent, and a ring.
    let strays = WatchData::new(
        vec![
            run(9, "freehand", Some(1), Some("2")),
            run(8, "freehand", Some(8), None),
            run(11, "freehand", Some(10), None),
            run(10, "freehand", Some(11), None),
        ],
        Vec::new(),
        Vec::new(),
        String::new(),
    );
    assert_eq!(
        strays.parent(&Node::Run(9)),
        Some(Node::Job("2".into())),
        "a run whose parent is out of view hangs under its job"
    );
    assert_eq!(
        strays.parent(&Node::Run(8)),
        None,
        "a run is not its own parent"
    );
    assert_eq!(strays.trail(&Node::Run(10)).len(), 2, "a ring ends");
    assert!(
        strays.job("2").is_some(),
        "a job that only runs name is still shown"
    );

    // Tokens: a job adds up what is below it and marks a tally; no count is a dash.
    let row = data.row_text(&Node::Job("1".into())).expect("a job row");
    let worker = data.row_text(&Node::Run(4)).expect("a worker row");
    let clean: RowText = data.row_text(&Node::Run(6)).expect("a clean-up row");
    assert_eq!(
        row.tokens, "≈2.7k",
        "10 + 500 + 1000 and 10 + 200 + 1000, one a tally"
    );
    assert!(row.is_live, "a run below the job is at work");
    assert_eq!(worker.tokens, "1.2k", "the worker's own count");
    assert_eq!(worker.detail, "run 4  freehand", "the worker's detail");
    assert_eq!(
        (worker.skill_count, clean.skill_count),
        (Some(3), Some(1)),
        "counts are the assignments, independent of observed reads"
    );
    assert_eq!(
        worker.model, "haiku-5-5",
        "the model as reported, shortened"
    );
    assert_eq!(
        (
            clean.tokens.as_str(),
            clean.spend.as_str(),
            clean.hit.as_str()
        ),
        ("-", "-", "-"),
        "a run with no count says so with a dash"
    );

    // Keys move in and out, and a refresh falls back to the nearest parent.
    let nav = Nav::default().refreshed(&data);
    assert_eq!(
        nav.selected_node(),
        Some(&Node::Run(7)),
        "home selects its first row"
    );
    let (nav, _) = on_key(&nav, Key::Down, &data);
    let (nav, _) = on_key(&nav, Key::In, &data);
    assert_eq!(nav.current(), Some(&Node::Job("1".into())), "in: the job");
    let (nav, _) = on_key(&nav, Key::Down, &data);
    let (nav, _) = on_key(&nav, Key::In, &data);
    assert_eq!(nav.current(), Some(&Node::Run(3)), "in: the orchestrator");
    assert_eq!(
        nav.selected_node(),
        Some(&Node::Run(4)),
        "its worker is selected"
    );
    // A scroll belongs to the current node. Moving the selection below
    // it or refreshing its data does not lose the reader's place.
    let mut nav = nav;
    nav.scroll = nav.scroll.resized(34, 10);
    let press = |nav: &Nav, code| {
        let key = Key::of(&KeyEvent::new(code, KeyModifiers::NONE));
        on_key(nav, key, &data).0
    };
    let nav = press(&nav, KeyCode::Char(']'));
    assert_eq!(nav.scroll.offset, 1);
    let nav = press(&nav, KeyCode::PageDown);
    assert_eq!(nav.scroll.offset, 10, "one line overlaps each page");
    assert_eq!(nav.selected_node(), Some(&Node::Run(4)));
    let nav = press(&nav, KeyCode::Down);
    assert_eq!(nav.selected_node(), Some(&Node::Run(5)));
    assert_eq!(nav.refreshed(&data).scroll.offset, 10);
    assert_eq!(press(&nav, KeyCode::Char('[')).scroll.offset, 9);
    assert_eq!(press(&nav, KeyCode::PageUp).scroll.offset, 1);
    assert_eq!(press(&nav, KeyCode::Esc).scroll.offset, 0);
    assert_eq!(nav.scroll.resized(11, 10).offset, 1, "resize clamps");
    let mut leaf = press(&nav, KeyCode::Enter);
    assert_eq!(leaf.scroll.offset, 0, "opening a new run starts at the top");
    leaf.scroll = leaf.scroll.resized(11, 10);
    for _ in 0..3 {
        leaf = press(&leaf, KeyCode::Down);
    }
    assert_eq!(leaf.scroll.offset, 1, "arrows stop at the end on a leaf");
    assert_eq!(press(&leaf, KeyCode::Up).scroll.offset, 0);
    let without_orchestrator = WatchData::new(
        vec![
            run(7, "freehand", None, None),
            run(2, "system-1", None, Some("1")),
        ],
        vec![job("1")],
        Vec::new(),
        String::new(),
    );
    let fallen = nav.refreshed(&without_orchestrator);
    assert_eq!(
        fallen.current(),
        Some(&Node::Job("1".into())),
        "the orchestrator gone, the view falls back to its job"
    );
    assert_eq!(fallen.scroll.offset, 0);
    let (home, action) = on_key(&nav, Key::Home, &data);
    assert_eq!((home.current(), action), (None, Action::Continue), "home");
    assert_eq!(on_key(&home, Key::Quit, &data).1, Action::Quit, "quit");
}
