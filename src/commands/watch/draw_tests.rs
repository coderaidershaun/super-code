//! Provides the tests of what `super-code watch` draws, to support a screen no
//! command-line test can drive so that the facts, trees, halts, patterns and
//! decisions it draws at any size are checked on a test backend with no terminal.

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::tests::{job, run, sample};
use super::*;
use crate::commands::watch::data::{Decided, PacketData, WatchData};

/// The screen as text, one string per line, at `width` by `height`.
fn screen(data: &WatchData, nav: &Nav, width: u16, height: u16) -> Vec<String> {
    render(data, nav, width, height).1
}

fn render(data: &WatchData, nav: &Nav, width: u16, height: u16) -> (Scroll, Vec<String>) {
    let mut scroll = Scroll::default();
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal
        .draw(|frame| scroll = crate::commands::watch::draw::draw(frame, data, nav, 1))
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let rows = (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol().to_owned())
                .collect::<String>()
        })
        .collect();
    (scroll, rows)
}

/// Follow each page as a user would, checking that the selection never moves.
fn pages(data: &WatchData, mut nav: Nav, width: u16, height: u16) -> String {
    let mut text = String::new();
    loop {
        let (scroll, rows) = render(data, &nav, width, height);
        text.push_str(&rows.join("\n"));
        text.push('\n');
        if scroll.offset + scroll.room >= scroll.total {
            return text;
        }
        nav.scroll = scroll;
        let (next, _) = on_key(&nav, Key::PageDown, data);
        assert!(next.scroll.offset > scroll.offset, "a page advances");
        assert_eq!(next.selected_node(), nav.selected_node());
        nav = next;
    }
}

/// The sample with its orchestrator, run 3, as the packet o1 of job 1, whose
/// pattern is fan-out with a critic.
fn with_pattern() -> WatchData {
    let mut runs = sample().runs;
    runs.iter_mut()
        .filter(|run| run.run == 3)
        .for_each(|run| run.label = Some("Billing".to_owned()));
    runs.iter_mut().filter(|run| run.run == 4).for_each(|run| {
        run.role = Some("critic".to_owned());
        run.resumed_from = Some(2);
    });
    let mut job = job("1");
    job.packets = vec![PacketData {
        id: "o1".to_owned(),
        label: "Billing".to_owned(),
        status: "running".to_owned(),
        pattern: Some("fan-out".to_owned()),
        decided: Some(Decided {
            tag: "fan-out+critic".to_owned(),
            reasons: "fan-out+critic: billing and export share no files".to_owned(),
            by_step: "fan-out+critic by step 4: two or more parts share no files".to_owned(),
            adds: "critic".to_owned(),
            reason: "billing and export share no files".to_owned(),
        }),
        run: Some(3),
        musts: Some((0, 2)),
        checks: Vec::new(),
        round: 0,
        step_ups: vec![crate::store::StepUp {
            round: Some(2),
            check_id: Some("M1".to_owned()),
            rung: Some(2),
            told_at: String::new(),
            taken_by: Some(4),
        }],
    }];
    WatchData::new(runs, vec![job], Vec::new(), String::new())
}

/// The view of job 1 with `selected` chosen, or opened on `at`.
fn opened(at: &[Node], selected: &[Node]) -> Nav {
    Nav {
        at: at.to_vec(),
        selected: selected.to_vec(),
        ..Nav::default()
    }
}

/// Kept as a unit test: what the screen draws at each size is the output of an
/// interactive view, which only a test backend can draw without a terminal.
#[test]
fn the_screen_draws_facts_trees_halts_patterns_and_decisions_at_any_size() {
    let job_one = Node::Job("1".into());

    // A job: its facts and the tree of its agents.
    let data = sample();
    let nav = opened(
        std::slice::from_ref(&job_one),
        &[job_one.clone(), Node::Run(2)],
    );
    let lines = screen(&data, &nav, 140, 30);
    let text = lines.join("\n");
    assert!(
        lines[0].contains("◆ super-code watch   home › job 1"),
        "the crumbs:\n{text}"
    );
    assert!(
        lines[1].contains("level 1 of 4   [job]"),
        "the level:\n{text}"
    );
    assert!(
        pages(&data, nav.clone(), 140, 30)
            .contains("tokens         ≈2.7k total  ·  20 in  ·  700 out"),
        "the job's tokens:\n{text}"
    );
    let row = |needle: &str| {
        lines
            .iter()
            .skip_while(|line| !line.contains("name") || !line.contains("state"))
            .find(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("no `{needle}` row:\n{text}"))
            .clone()
    };
    let worker = row("worker");
    assert!(
        worker.contains("└─ worker freehand 4") && worker.contains("✓ completed"),
        "the worker row: {worker}"
    );
    let helper = row("helper");
    assert!(
        helper.contains("● ") && helper.contains("▶ running") && helper.contains("≈1.5k"),
        "the helper row: {helper}"
    );
    // An overview never reveals skill names, and a skilled worker keeps
    // the same single row as a run given none, even on a narrow screen.
    for width in [140, 80, 50, 40] {
        let rows = screen(&data, &nav, width, 30);
        let screen = rows.join("\n");
        assert!(!screen.contains("test-tdd") && !screen.contains("audit-smells-kit"));
        let at = rows
            .iter()
            .position(|r| r.contains("└─ worker"))
            .expect("worker");
        assert!(rows[at + 1].contains("helper"), "{screen}");
        let header = rows
            .iter()
            .find(|r| r.contains("name") && r.contains("state"))
            .expect("header");
        let skills = header
            .split_once("skills")
            .expect("skills column")
            .0
            .chars()
            .count();
        let counts = (at - 2..=at + 2)
            .map(|i| {
                rows[i]
                    .chars()
                    .skip(skills)
                    .take(6)
                    .find(char::is_ascii_digit)
                    .expect("skill count")
            })
            .collect::<String>();
        assert_eq!(
            counts, "00301",
            "correct assigned count in each row:\n{screen}"
        );
    }
    for (width, height) in [(1, 1), (10, 6), (20, 9), (32, 11)] {
        let _ = screen(&data, &nav, width, height);
    }
    let home = opened(&[], std::slice::from_ref(&job_one));
    let preview = screen(&data, &home, 80, 24).join("\n");
    assert!(
        preview.contains("job 1 · Add") && preview.contains("status"),
        "{preview}"
    );
    assert!(!preview.contains("test-tdd"), "{preview}");
    assert!(preview.contains("Workflow  3/8 done") && preview.contains("8 Deliver"));
    assert!(text.contains("Workflow  3/8 done") && text.contains("Build"));
    let mut lead = sample();
    use crate::commands::watch::data::{Details, Lead};
    lead.details.insert(
        "1".to_owned(),
        Details {
            lead: Some(Lead {
                vendor: "codex".to_owned(),
                model: Some("gpt-test".to_owned()),
                effort: Some("high".to_owned()),
                skills: vec!["lead-kit".to_owned()],
            }),
            ..Details::default()
        },
    );
    let job_row = lead.row_text(&job_one).unwrap();
    assert_eq!(job_row.skill_count, Some(1));
    assert_eq!(job_row.model, "gpt-test");
    let home_text = screen(&lead, &home, 80, 24).join("\n");
    assert!(home_text.contains("gpt-test") && !home_text.contains("lead-kit"));
    let overview = pages(&lead, nav.clone(), 80, 24);
    assert!(overview.contains("lead codex") && !overview.contains("lead-kit"));
    let lead_view = opened(&[job_one.clone(), Node::Lead("1".into())], &[]);
    let lead_lines = screen(&lead, &lead_view, 80, 24);
    assert!(lead_lines[5].contains("skills (1)") && lead_lines[5].contains("lead-kit"));
    assert!(!lead_lines.join("\n").contains("Workflow"));
    // Varying model names need room when several vendors share a table.
    let mut varied = sample();
    varied
        .runs
        .iter_mut()
        .find(|r| r.run == 3)
        .unwrap()
        .model_reported = Some("gemini-4-hydrogen".to_owned());
    let mixed = screen(&varied, &nav, 80, 24).join("\n");
    assert!(
        mixed.contains("gemini-4-hydrogen") && mixed.contains("haiku-5-5"),
        "{mixed}"
    );
    let worker = opened(
        &[job_one.clone(), Node::Run(3), Node::Run(4)],
        &[job_one.clone(), Node::Run(3), Node::Run(4), Node::Run(5)],
    );
    let help = screen(&data, &on_key(&worker, Key::Help, &data).0, 80, 24).join("\n");
    assert!(help.contains("Scroll the summary") && help.contains("Assigned count"));
    let (scroll, rows) = render(&data, &worker, 80, 24);
    assert!(rows[3].contains("status") && rows[4].contains("model"));
    assert!(!rows.join("\n").contains("Workflow"));
    assert!(
        rows[5].contains("skills (3)")
            && rows[5].contains("code-essentials-kit, ✓test-tdd, code-simplicity")
    );
    assert!(rows[13].contains("[ ] scroll") && rows[13].contains("PgUp PgDn"));
    assert_eq!(scroll.room, 10);
    assert!(scroll.total > scroll.room);
    let mut worker = worker;
    worker.scroll = scroll;
    let (next, _) = on_key(&worker, Key::PageDown, &data);
    let scrolled = screen(&data, &next, 80, 24);
    assert_ne!(scrolled[3], rows[3], "paging advances the summary");
    assert_eq!(scrolled[14..], rows[14..], "the tree is stationary");
    let (back, _) = on_key(&next, Key::PageUp, &data);
    assert_eq!(screen(&data, &back, 80, 24), rows);
    let narrow = pages(&data, worker, 40, 18);
    for fact in [
        "code-essentials-kit",
        "✓test-tdd",
        "code-simplicity",
        "test-tdd/SKILL.md",
    ] {
        assert!(
            narrow.contains(fact),
            "no skill or path disappears:\n{narrow}"
        );
    }
    assert!(
        lines[29].contains("store /project/.super-code/runs.db"),
        "the store:\n{text}"
    );

    // A short terminal keeps a table row and scrolling for hidden details.
    let short = screen(
        &data,
        &opened(
            std::slice::from_ref(&job_one),
            &[job_one.clone(), Node::Run(2)],
        ),
        140,
        11,
    )
    .join("\n");
    assert!(short.contains("[ ] scroll"), "the short screen:\n{short}");
    assert!(
        short.contains("system-1"),
        "the short screen keeps rows:\n{short}"
    );

    // An empty store says why and which store it is; an open halt comes first.
    let empty = WatchData::new(
        Vec::new(),
        Vec::new(),
        Vec::new(),
        "/elsewhere/runs.db".to_owned(),
    );
    let text = screen(&empty, &Nav::default().refreshed(&empty), 120, 12).join("\n");
    assert!(
        text.contains("This store holds no run.") && text.contains("store /elsewhere/runs.db"),
        "the empty store:\n{text}"
    );
    let halted = WatchData::new(
        Vec::new(),
        Vec::new(),
        vec!["skill-missing: the config names code-x".to_owned()],
        String::new(),
    );
    let lines = screen(&halted, &Nav::default(), 100, 8);
    assert!(
        lines[1].starts_with(" ■ HALT skill-missing: the config names code-x"),
        "the halt: {}",
        lines[1]
    );

    // An orchestrator's pattern: in its row, cut as the screen narrows, and its
    // reasons when opened.
    let data = with_pattern();
    let in_job = opened(
        std::slice::from_ref(&job_one),
        &[job_one.clone(), Node::Run(3)],
    );
    for (width, shown) in [
        (140, "orchestrator Billing pattern fan-out+critic "),
        (100, "orch Billing · fan-out+critic "),
        (80, "orch Billing · fan-out+c… "),
    ] {
        let lines = screen(&data, &in_job, width, 30);
        let row = lines
            .iter()
            .find(|line| line.contains(" Billing ") && line.contains("orch"))
            .unwrap_or_else(|| panic!("an orchestrator row at {width}"));
        assert!(
            row.contains(shown),
            "the orchestrator row at {width}: {row}"
        );
    }
    let header = |width| {
        screen(&data, &in_job, width, 30)
            .into_iter()
            .find(|line| line.contains("name") && line.contains("state"))
            .unwrap_or_else(|| panic!("a header row at {width}"))
    };
    for (width, kept, gone) in [
        (55, "tokens", "model"),
        (45, "skills", "tokens"),
        (20, "state", "hit"),
    ] {
        let header = header(width);
        assert!(
            header.contains(kept) && !header.contains(gone),
            "the columns at {width} keep {kept} and drop {gone}: {header}"
        );
    }
    let worker = data.row_text(&Node::Run(4)).expect("worker");
    assert!(
        worker.pattern.is_none() && worker.name.starts_with("↻ ⇧ [critic] "),
        "a worker has no pattern, and marks for its resume, step-up and role: {}",
        worker.name
    );
    let text = pages(
        &data,
        opened(
            &[job_one.clone(), Node::Run(3)],
            &[job_one.clone(), Node::Run(3), Node::Run(4)],
        ),
        140,
        60,
    );
    // The facts of its choices follow their own line; what it said is marked so.
    assert!(
        text.contains("│ Decisions ")
            && text.contains(
                "pattern        fan-out+critic by step 4: two or more parts share no files"
            )
            && text.contains("additions      critic")
            && text.contains("rationale      billing and export share no files"),
        "the opened orchestrator:\n{text}"
    );
    let job_text = pages(&data, in_job, 140, 30);
    assert!(
        job_text.contains("o1 Billing  running  pattern fan-out+critic  musts 0/2"),
        "the job's packets:\n{job_text}"
    );

    // A decision says which step it is and what its answer was for.
    let mut pattern = run(2, "system-1", None, Some("1"));
    pattern.label = Some("how many orchestrators?".to_owned());
    pattern.step = Some("count-orchestrators".to_owned());
    pattern.final_message = Some("{\"count\": 1}".to_owned());
    let data = WatchData::new(
        vec![run(8, "system-1", None, Some("1")), pattern],
        vec![job("1")],
        Vec::new(),
        String::new(),
    );
    let text = screen(
        &data,
        &opened(
            std::slice::from_ref(&job_one),
            &[job_one.clone(), Node::Run(2)],
        ),
        140,
        30,
    )
    .join("\n");
    assert!(
        text.contains("plan Split by feature"),
        "the decision row:\n{text}"
    );
    assert!(
        text.contains("decision system-1 8"),
        "an older run keeps its kind:\n{text}"
    );
    let text = screen(
        &data,
        &opened(&[job_one.clone(), Node::Run(2)], &[job_one, Node::Run(2)]),
        200,
        30,
    )
    .join("\n");
    assert!(
        text.contains("for            Names one orchestrator per feature in the brief.")
            && text.contains("answer         {\"count\": 1}"),
        "the opened decision:\n{text}"
    );

    // The texts: cut to terminal columns, never rounded up.
    use crate::commands::watch::view::{
        cost_text, duration_text, ellipsis, fit_crumbs, short_count,
    };
    assert_eq!(
        [
            ellipsis("hello", 5),
            ellipsis("hello world", 6),
            ellipsis("構築する仕事", 8),
            ellipsis("構築する仕事", 6),
            ellipsis("abc", 0),
            ellipsis("abc", 1)
        ],
        ["hello", "hello…", "構築す…", "構築…", "", "…"],
        "an ellipsis counts columns and keeps wide characters whole"
    );
    assert_eq!(
        [
            short_count(950),
            short_count(61_049),
            short_count(999_999),
            short_count(1_250_000)
        ],
        ["950", "61.0k", "999.9k", "1.2M"],
        "counts are cut, not rounded"
    );
    assert_eq!(
        [
            cost_text(0.0),
            cost_text(0.000_4),
            cost_text(0.042_9),
            cost_text(12.349),
            duration_text(125_000)
        ],
        ["$0", "<$0.001", "$0.042", "$12.34", "2m05s"],
        "costs are cut, not rounded, and a duration reads in minutes"
    );
    let crumbs: Vec<String> = ["home", "job 3", "orchestrator billing", "worker tests"]
        .map(str::to_owned)
        .into();
    assert_eq!(fit_crumbs(&crumbs, 80), crumbs, "the crumbs fit");
    assert_eq!(
        fit_crumbs(&crumbs, 40),
        ["…", "orchestrator billing", "worker tests"],
        "the crumbs nearest home give way first"
    );
    assert_eq!(
        fit_crumbs(&crumbs, 10),
        ["worker te…"],
        "the last crumb is cut"
    );
}

#[path = "workflow_tests.rs"]
mod workflow_tests;
