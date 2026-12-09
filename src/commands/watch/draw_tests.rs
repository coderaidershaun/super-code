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
        is_help_shown: false,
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
        text.contains("tokens         ≈ in 20  cache-w 0  cache-r 2.0k  out 700"),
        "the job's tokens:\n{text}"
    );
    let row = |needle: &str| {
        lines
            .iter()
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
    // Under a run with skills, one line names each in full, the opened ones
    // marked, inside the tree and joined to its child; it wraps only when the
    // width forces it.
    let at = |needle: &str| lines.iter().position(|line| line.contains(needle));
    let worker_at = at("└─ worker freehand 4").expect("a worker row");
    assert!(
        lines[worker_at + 1]
            .contains("   │ skills code-essentials-kit  ✓test-tdd  code-simplicity "),
        "the worker's skills line:\n{text}"
    );
    let clean_at = at("code-clean-orchestration").expect("a clean-up row");
    assert!(
        lines[clean_at + 1].contains("  skills ✓audit-smells-kit "),
        "the clean-up's skills line:\n{text}"
    );
    let narrow = screen(&data, &nav, 50, 30);
    let worker_at = narrow
        .iter()
        .position(|line| line.contains("worker"))
        .expect("a narrow worker row");
    assert!(
        narrow[worker_at + 1].contains("skills code-essentials-kit  ✓test-tdd")
            && narrow[worker_at + 2]
                .trim_end_matches([' ', '│'])
                .ends_with("code-simplicity"),
        "the skills wrap only when the width forces it:\n{}",
        narrow.join("\n")
    );
    assert!(
        lines[29].contains("store /project/.super-code/runs.db"),
        "the store:\n{text}"
    );

    // A short terminal keeps half the body for the rows and says what it hid.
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
    assert!(
        short.contains("more lines; a taller terminal shows them"),
        "the short screen:\n{short}"
    );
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
        (100, "orch Billing pattern fan-out+cri… "),
        (80, "orch Billing pattern fan… "),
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
            .find(|line| line.contains("name"))
            .unwrap_or_else(|| panic!("a header row at {width}"))
    };
    for (width, kept, gone) in [
        (55, "tokens", "model"),
        (45, "hit", "tokens"),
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
    let text = screen(
        &data,
        &opened(
            &[job_one.clone(), Node::Run(3)],
            &[job_one.clone(), Node::Run(3), Node::Run(4)],
        ),
        140,
        60,
    )
    .join("\n");
    // The facts of its choices follow their own line; what it said is marked so.
    assert!(
        text.contains("│ Decisions ")
            && text.contains(
                "pattern        fan-out+critic by step 4: two or more parts share no files"
            )
            && text.contains("additions      critic")
            && text.contains("it said        billing and export share no files"),
        "the opened orchestrator:\n{text}"
    );
    let job_text = screen(&data, &in_job, 140, 30).join("\n");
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
        text.contains("sizing how many orchestrators?"),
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
        text.contains("for            Sizing the work, after the brief")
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
