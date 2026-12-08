//! Tests of how runs hang under jobs and runs in `super-code watch`, what each is
//! called, how the keys move, and what the screen draws, with no terminal.

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::commands::watch::data::{Decided, JobData, PacketData, WatchData};
use crate::commands::watch::view::RowText;
use crate::store::RunRecord;

/// A run of `purpose` with a label, the run that started it, and its job.
fn run(id: i64, purpose: &str, parent: Option<i64>, job: Option<&str>) -> RunRecord {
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
        job: job.map(str::to_owned),
        packet: None,
        skills_read: Vec::new(),
        step: None,
    }
}

fn job(id: &str) -> JobData {
    JobData {
        id: id.to_owned(),
        status: Some("running".to_owned()),
        request: Some("Add a --json flag to show.".to_owned()),
        said: None,
        base: None,
        stop_reason: None,
        packets: Vec::new(),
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
/// started a helper, and a lens. Run 7 started on its own, outside any job.
fn sample() -> WatchData {
    let mut worker = run(4, "code-writing", Some(3), Some("1"));
    worker.skills = ["code-essentials", "code-tdd", "code-philosophy"]
        .map(str::to_owned)
        .to_vec();
    worker.skills_read = vec!["code-tdd/SKILL.md".to_owned()];
    let mut lens = run(6, "code-clean-prune", None, Some("1"));
    lens.skills = vec!["code-smells".to_owned()];
    lens.skills_read = vec!["code-smells/SKILL.md".to_owned()];
    let runs = vec![
        run(7, "freehand", None, None),
        lens,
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
        "postgres://me@db:5432/records".to_owned(),
    )
}

fn shown(data: &WatchData, at: Option<&Node>) -> Vec<(Node, usize)> {
    data.rows(at)
        .into_iter()
        .map(|row| (row.node, row.indent))
        .collect()
}

#[test]
fn a_run_hangs_under_the_run_that_started_it_else_under_its_job_else_at_home() {
    let data = sample();

    assert_eq!(
        shown(&data, None),
        [(Node::Run(7), 0), (Node::Job("1".into()), 0)]
    );
    assert_eq!(
        shown(&data, Some(&Node::Job("1".into()))),
        [
            (Node::Run(2), 0),
            (Node::Run(3), 0),
            (Node::Run(4), 1),
            (Node::Run(5), 2),
            (Node::Run(6), 0),
        ]
    );
    assert_eq!(
        data.trail(&Node::Run(5)),
        [
            Node::Job("1".into()),
            Node::Run(3),
            Node::Run(4),
            Node::Run(5)
        ]
    );
}

#[test]
fn each_run_is_named_by_what_it_is_for_and_who_started_it() {
    let data = sample();
    let kind = |id| data.kind(&Node::Run(id));

    assert_eq!(kind(2), Kind::Decision);
    assert_eq!(kind(3), Kind::Orchestrator);
    assert_eq!(kind(4), Kind::Worker);
    assert_eq!(kind(5), Kind::Helper);
    assert_eq!(kind(6), Kind::Lens);
    assert_eq!(kind(7), Kind::Agent);
}

#[test]
fn a_run_whose_parent_is_out_of_view_hangs_under_its_job_and_a_ring_ends() {
    let runs = vec![
        run(9, "code-writing", Some(1), Some("2")),
        run(8, "freehand", Some(8), None),
        run(11, "freehand", Some(10), None),
        run(10, "freehand", Some(11), None),
    ];
    let data = WatchData::new(runs, Vec::new(), Vec::new(), String::new());

    assert_eq!(data.parent(&Node::Run(9)), Some(Node::Job("2".into())));
    assert_eq!(
        data.parent(&Node::Run(8)),
        None,
        "a run is not its own parent"
    );
    assert_eq!(data.trail(&Node::Run(10)).len(), 2);
    assert!(
        data.job("2").is_some(),
        "a job that only runs name is still shown"
    );
}

#[test]
fn a_job_adds_up_the_tokens_below_it_and_marks_a_tally() {
    let data = sample();

    let row = data.row_text(&Node::Job("1".into())).expect("a row");
    let worker = data.row_text(&Node::Run(4)).expect("a row");

    // 10 + 500 + 1000 and 10 + 200 + 1000: one of them is a tally.
    assert_eq!(row.tokens, "≈2.7k");
    assert!(row.is_live, "a run below it is at work");
    assert_eq!(worker.tokens, "1.2k");
    assert_eq!(worker.detail, "run 4  code-writing");
    let opened = |name: &str, opened| (name.to_owned(), opened);
    assert_eq!(
        worker.skills,
        [
            opened("code-essentials", false),
            opened("code-tdd", true),
            opened("code-philosophy", false)
        ]
    );
    assert_eq!(worker.model, "haiku-5-5");
}

#[test]
fn keys_move_in_and_out_and_a_refresh_falls_back_to_the_nearest_parent() {
    let data = sample();
    let nav = Nav::default().refreshed(&data);
    assert_eq!(nav.selected_node(), Some(&Node::Run(7)));

    let (nav, _) = on_key(&nav, Key::Down, &data);
    let (nav, _) = on_key(&nav, Key::In, &data);
    assert_eq!(nav.current(), Some(&Node::Job("1".into())));
    let (nav, _) = on_key(&nav, Key::Down, &data);
    let (nav, _) = on_key(&nav, Key::In, &data);
    assert_eq!(nav.current(), Some(&Node::Run(3)));
    assert_eq!(nav.selected_node(), Some(&Node::Run(4)));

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
    assert_eq!(fallen.current(), Some(&Node::Job("1".into())));

    let (home, action) = on_key(&nav, Key::Home, &data);
    assert_eq!(home.current(), None);
    assert_eq!(action, Action::Continue);
    assert_eq!(on_key(&home, Key::Quit, &data).1, Action::Quit);
}

/// The screen as text, one string per line, at `width` by `height`.
fn screen(data: &WatchData, nav: &Nav, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal
        .draw(|frame| crate::commands::watch::draw::draw(frame, data, nav, 1))
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol().to_owned())
                .collect::<String>()
        })
        .collect()
}

#[test]
fn the_screen_of_a_job_shows_its_facts_and_the_tree_of_its_agents() {
    let data = sample();
    let nav = Nav {
        at: vec![Node::Job("1".into())],
        selected: vec![Node::Job("1".into()), Node::Run(2)],
        is_help_shown: false,
    };

    let lines = screen(&data, &nav, 140, 30);
    let text = lines.join("\n");

    assert!(
        lines[0].contains("◆ super-code watch   home › job 1"),
        "{text}"
    );
    assert!(lines[1].contains("level 1 of 4   [job]"), "{text}");
    assert!(
        text.contains("tokens         ≈ in 20  cache-w 0  cache-r 2.0k  out 700"),
        "{text}"
    );
    let worker = lines
        .iter()
        .find(|line| line.contains("worker"))
        .expect("a worker row");
    assert!(worker.contains("└─ worker code-writing 4"), "{text}");
    assert!(worker.contains("✓ completed"), "{worker}");
    // Under a run with skills, one line names each in full, the opened ones
    // marked, inside the tree and joined to its child; it wraps only when the
    // width forces it.
    let at = |text: &str| lines.iter().position(|line| line.contains(text));
    let worker_at = at("└─ worker code-writing 4").expect("a worker row");
    assert!(
        lines[worker_at + 1].contains("   │ skills code-essentials  ✓code-tdd  code-philosophy "),
        "{text}"
    );
    let lens_at = at("code-clean-prune").expect("a lens row");
    assert!(
        lines[lens_at + 1].contains("  skills ✓code-smells "),
        "{text}"
    );
    let narrow = screen(&data, &nav, 50, 30);
    let worker_at = narrow
        .iter()
        .position(|line| line.contains("worker"))
        .expect("a narrow worker row");
    assert!(
        narrow[worker_at + 1].contains("skills code-essentials  ✓code-tdd")
            && narrow[worker_at + 2]
                .trim_end_matches([' ', '│'])
                .ends_with("code-philosophy"),
        "{}",
        narrow.join("\n")
    );
    let helper = lines
        .iter()
        .find(|line| line.contains("helper"))
        .expect("a helper row");
    assert!(
        helper.contains("● ") && helper.contains("▶ running") && helper.contains("≈1.5k"),
        "{helper}"
    );
    assert!(
        lines[29].contains("store postgres://me@db:5432/records"),
        "{text}"
    );
}

#[test]
fn an_empty_store_says_why_and_which_store_it_is() {
    let data = WatchData::new(
        Vec::new(),
        Vec::new(),
        Vec::new(),
        "postgres://me@elsewhere:5432/records".to_owned(),
    );
    let nav = Nav::default().refreshed(&data);

    let text = screen(&data, &nav, 120, 12).join("\n");

    assert!(
        text.contains("No run is recorded for this project yet."),
        "{text}"
    );
    assert!(
        text.contains("store postgres://me@elsewhere:5432/records"),
        "{text}"
    );
}

#[test]
fn an_open_halt_is_the_first_thing_under_the_top_bar() {
    let data = WatchData::new(
        Vec::new(),
        Vec::new(),
        vec!["skill-missing: the config names code-x".to_owned()],
        String::new(),
    );

    let lines = screen(&data, &Nav::default(), 100, 8);

    assert!(lines[1].starts_with(" ■ HALT skill-missing: the config names code-x"));
}

#[test]
fn a_row_of_a_run_with_no_count_says_so_with_a_dash() {
    let data = sample();
    let lens: RowText = data.row_text(&Node::Run(6)).expect("a row");
    assert_eq!(
        (lens.tokens.as_str(), lens.spend.as_str(), lens.hit.as_str()),
        ("-", "-", "-")
    );
}

/// The sample with its orchestrator, run 3, as the packet o1 of job 1, whose
/// pattern is fan-out with a critic.
fn with_pattern() -> WatchData {
    let mut runs = sample().runs;
    runs.iter_mut()
        .filter(|run| run.run == 3)
        .for_each(|run| run.label = Some("Billing".to_owned()));
    let mut job = job("1");
    job.packets = vec![PacketData {
        id: "o1".to_owned(),
        label: "Billing".to_owned(),
        status: "running".to_owned(),
        pattern: Some("fan-out".to_owned()),
        decided: Some(Decided {
            tag: "fan-out+critic".to_owned(),
            reasons: "fan-out (decomposable, not sequential) + critic (hard_to_judge)".to_owned(),
            roles: "worker: worker = claude/sonnet/medium; critic: critic = claude/opus/high"
                .to_owned(),
            stepped_up_by: None,
        }),
        run: Some(3),
        musts: Some((0, 2)),
        checks: Vec::new(),
        round: 0,
    }];
    WatchData::new(runs, vec![job], Vec::new(), String::new())
}

#[test]
fn an_orchestrator_shows_its_pattern_in_its_row_and_its_reasons_when_opened() {
    let data = with_pattern();
    let in_job = Nav {
        at: vec![Node::Job("1".into())],
        selected: vec![Node::Job("1".into()), Node::Run(3)],
        is_help_shown: false,
    };
    // Wide, the whole pattern after its word; narrower, the kind is
    // shortened, then the value is cut.
    for (width, shown) in [
        (140, "orchestrator Billing pattern fan-out+critic "),
        (100, "orch Billing pattern fan-out+cri… "),
        (80, "orch Billing pattern fan… "),
    ] {
        let lines = screen(&data, &in_job, width, 30);
        let row = lines
            .iter()
            .find(|line| line.contains(" Billing ") && line.contains("orch"))
            .unwrap_or_else(|| panic!("an orchestrator row at {width}"));
        assert!(row.contains(shown), "{width}: {row}");
    }
    assert_eq!(data.row_text(&Node::Run(4)).expect("worker").pattern, None);

    let opened = Nav {
        at: vec![Node::Job("1".into()), Node::Run(3)],
        selected: vec![Node::Job("1".into()), Node::Run(3), Node::Run(4)],
        is_help_shown: false,
    };
    let text = screen(&data, &opened, 140, 30).join("\n");
    assert!(
        text.contains(
            "pattern        fan-out (decomposable, not sequential) + critic (hard_to_judge)"
        ),
        "{text}"
    );
    assert!(
        text.contains("roles          worker: worker = claude/sonnet/medium; critic: critic"),
        "{text}"
    );
    let job_text = screen(&data, &in_job, 140, 30).join("\n");
    assert!(
        job_text.contains("o1 Billing  running  pattern fan-out+critic  musts 0/2"),
        "{job_text}"
    );
}

#[test]
fn a_decision_says_which_step_it_is_and_what_its_answer_was_for() {
    let mut pattern = run(2, "system-1", None, Some("1"));
    pattern.label = Some("which pattern for o1 Billing?".to_owned());
    pattern.step = Some("choose-pattern".to_owned());
    pattern.final_message = Some("{\"hard\": false}".to_owned());
    let old = run(8, "system-1", None, Some("1"));
    let data = WatchData::new(
        vec![old, pattern],
        vec![job("1")],
        Vec::new(),
        String::new(),
    );
    let in_job = Nav {
        at: vec![Node::Job("1".into())],
        selected: vec![Node::Job("1".into()), Node::Run(2)],
        is_help_shown: false,
    };

    let text = screen(&data, &in_job, 140, 30).join("\n");
    assert!(
        text.contains("choosing which pattern for o1 Billing?"),
        "{text}"
    );
    assert!(
        text.contains("decision system-1 8"),
        "an older run keeps its kind: {text}"
    );

    let opened = Nav {
        at: vec![Node::Job("1".into()), Node::Run(2)],
        selected: vec![Node::Job("1".into()), Node::Run(2)],
        is_help_shown: false,
    };
    let text = screen(&data, &opened, 200, 30).join("\n");
    assert!(
        text.contains("for            Choosing the pattern, at packets ready"),
        "{text}"
    );
    assert!(text.contains("answer         {\"hard\": false}"), "{text}");
}
