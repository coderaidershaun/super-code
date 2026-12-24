//! Provides interactive screen tests, to support keyboard-only use so that
//! changing size or drilling into a run never hides essential information.

use super::*;
use crate::commands::watch::{apply, draw, view::*, workflow::STEPS};
use ratatui::{Terminal, backend::TestBackend};

/// Drive the same event handler and renderer as the terminal.
impl Screen {
    pub(super) fn render(&mut self, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| draw::draw(frame, &self.data, &mut self.nav, 1))
            .unwrap();
        let cells = &terminal.backend().buffer().content;
        cells
            .chunks(width.into())
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn pages(&mut self, width: u16) -> String {
        let mut text = self.render(width, 18);
        while self.nav.scroll.offset + self.nav.scroll.room < self.nav.scroll.total {
            let old = self.nav.scroll.offset;
            let selected = self.nav.selected_node().cloned();
            self.press(PageDown);
            text.push_str(&self.render(width, 18));
            assert!(self.nav.scroll.offset > old);
            assert_eq!(self.nav.selected_node(), selected.as_ref());
        }
        text
    }
}

fn contains(text: &str, expected: &[&str]) {
    for part in expected {
        assert!(text.contains(part), "missing {part:?} in\n{text}");
    }
}

/// Kept as a unit test: only a terminal backend can check the visible rows and scroll bounds.
#[test]
fn the_table_keeps_its_selection_while_the_summary_pages_and_resizes() {
    let mut screen = Screen::new(demo::sample(STEPS.len()));
    let mut runs = screen.data.runs.iter_mut();
    let worker = runs.find(|run| run.run == 6).unwrap();
    worker.model_reported = Some("claude-haiku-5-5".into());
    worker.skills_from = None;
    worker.cost_usd = Some(0.0429);
    worker.role = Some("critic".into());
    worker.resumed_from = Some(2);
    worker.final_message = Some("### Changes\n- **[words.py](file:///long/path(x)/words.py)** counts words.\n- [tests](file:///cut".into());
    runs.find(|r| r.run == 4).unwrap().label = Some("Words".into());
    let packet = &mut screen.data.jobs[0].packets[0];
    packet.step_ups.push(crate::store::StepUp {
        round: Some(2),
        check_id: Some("M1".into()),
        rung: Some(2),
        told_at: String::new(),
        taken_by: Some(6),
    });
    let choice = packet.decided.as_mut().unwrap();
    choice.tag = "fan-out+critic".into();
    choice.adds = "critic".into();
    screen.keys("\n");
    for (width, height) in [(1, 1), (10, 6), (20, 9), (32, 11)] {
        screen.render(width, height);
    }
    for (width, kept, gone) in [
        (140, "Words pattern fan-out+critic", "test-tdd"),
        (80, "gemini-4-hydrogen", "test-tdd"),
        (55, "tokens", "model"),
        (45, "skills", "tokens"),
        (20, "state", "hit"),
    ] {
        let text = screen.render(width, 32);
        let table = text.split_once("╭ Agents").unwrap().1;
        contains(table, &[kept]);
        assert!(!table.contains(gone), "{table}");
    }
    let job = screen.render(140, 30);
    let worker = job
        .lines()
        .find(|line| line.contains("└─ worker ↻"))
        .unwrap();
    contains(
        worker,
        &["⇧ [critic]", "✓ completed", "haiku-5-5", "$0.042"],
    );
    assert!(
        worker.split_whitespace().any(|word| word == "2"),
        "{worker}"
    );
    contains(&job, &["lead codex", "plan Split by feature"]);
    assert!(!job.contains("agent-prompt-validation"));
    screen.keys(" ");
    let side_by_side = screen.render(160, 24);
    assert!(
        side_by_side
            .lines()
            .any(|r| r.contains("╭ Agents") && r.contains("lead of job 1"))
    );
    contains(
        &side_by_side,
        &["Preview", "skills (1)", "agent-prompt-validation"],
    );
    screen.keys("j");
    contains(
        &screen.render(160, 24),
        &["decision #1", "Keep the original prompt."],
    );
    screen.keys(" ");
    for (id, answer) in [
        (2, "Word counter"),
        (5, "Keep the original prompt."),
        (7, "Count words from standard input"),
    ] {
        screen.keys(&format!("/#{id}\n\n"));
        let text = screen.render(80, 24);
        contains(&text, &[&format!("answer         {answer}")]);
        screen.press(Esc);
        screen.press(Esc);
    }
    screen.keys("/#4\n\n");
    let start = screen.render(80, 18);
    screen.press(PageDown);
    let next = screen.render(80, 18);
    assert_ne!(start, next);
    assert_eq!(
        start.split_once("╭ Agents").unwrap().1,
        next.split_once("╭ Agents").unwrap().1
    );
    screen.press(PageUp);
    assert_eq!(screen.render(80, 18), start);
    contains(
        &screen.pages(100),
        &[
            "Decisions",
            "additions      critic",
            "rationale",
            "One worker owns both Python files.",
            "≥$0.042 spent",
        ],
    );
    screen.keys("G\n");
    let worker = screen.pages(40);
    contains(
        &worker,
        &[
            "skills (2)",
            "✓code-comments",
            "test-tdd",
            "code-comments/SKILL.md",
            "• words.py counts",
            "• tests…",
            "M1 · required · passed",
            "M2 · required · passed",
        ],
    );
    assert!(!worker.contains("file:///") && !worker.contains("╭ Agents"));

    check_store_recovery();
    check_master_navigation();
    check_compact_values();
    check_completed_parent();
    check_delivered_job();
    check_unavailable_validation();
    check_agent_space();
    check_reports();
}

fn check_reports() {
    let mut screen = Screen::new(demo::sample(demo::BUILD));
    screen.keys("\nG");
    let compact = screen.render(80, 24);
    contains(
        &compact,
        &["run 6 · Checking how Unicode spaces", "Space preview"],
    );
    contains(&screen.render(120, 24), &["Called Read"]);
    screen.press(Enter);
    contains(
        &screen.render(80, 24),
        &[
            "Called Read",
            "Checking how Unicode spaces",
            "The counter now reads standard input.",
        ],
    );
    let mut clean = Screen::new(demo::sample(6));
    clean.keys("\nG\n");
    contains(
        &clean.render(80, 24),
        &[
            "inline (3)",
            "code-names-and-types",
            "code-simplicity",
            "code-comments",
        ],
    );
}

fn check_agent_space() {
    let sample = demo::sample(demo::BUILD);
    let mut runs = sample.runs;
    for id in 7..=36 {
        let mut worker = demo::sample(demo::BUILD).runs.remove(0);
        worker.run = id;
        worker.label = Some(format!("Task {id}"));
        runs.insert(0, worker);
    }
    let mut screen = Screen::new(WatchData::new(runs, sample.jobs, vec![], String::new()));
    screen.press(Enter);
    for (width, height, capacity) in [
        (40, 24, 14),
        (54, 24, 15),
        (80, 24, 16),
        (80, 36, 28),
        (120, 36, 28),
        (150, 36, 28),
    ] {
        let text = screen.render(width, height);
        let (summary, agents) = text.split_once("╭ Agents").unwrap();
        for (name, description) in STEPS {
            contains(summary, &[name]);
            assert!(!summary.contains(description), "{summary}");
        }
        let visible = agents.lines().filter(|row| row.starts_with('│')).skip(1);
        assert!(visible.count() >= capacity, "{text}");
        if width >= 80 {
            assert!(
                summary
                    .lines()
                    .any(|line| line.contains("✓ Brief") && line.contains("○ Deliver")),
                "{text}"
            );
        }
    }
    screen.keys("G");
    let last = screen.render(80, 24);
    contains(&last, &["Task 36", "36 / 36"]);
    screen.press(PageDown);
    let scrolled = screen.render(80, 24);
    assert_ne!(last, scrolled);
    assert_eq!(
        last.split_once("╭ Agents").unwrap().1,
        scrolled.split_once("╭ Agents").unwrap().1
    );
    screen.press(PageUp);
    assert_eq!(last, screen.render(80, 24));
    for close in [Tab, Esc] {
        screen.press(Tab);
        screen.render(80, 12);
        screen.press(PageDown);
        assert!(!screen.render(80, 12).contains("╭ Agents"));
        assert!(screen.nav.scroll.offset > 0);
        screen.press(close);
        assert_eq!(last, screen.render(80, 24));
    }
    for height in 1..=10 {
        contains(&screen.render(54, height), &["▌"]);
    }
}

fn check_master_navigation() {
    let mut empty = WatchData::default();
    empty.activity.empty_masters.insert(1, false);
    empty.kids = empty.children_of_every_node();
    let mut screen = Screen::new(empty);
    contains(
        &screen.render(110, 28),
        &["Masters, jobs and runs", "master 1", "planning"],
    );
    screen.press(Enter);
    contains(
        &screen.render(110, 28),
        &["0 jobs", "super-code master resume 1"],
    );
    assert_eq!(screen.nav.current(), Some(&Node::Master(1)));

    let mut data = demo::sample(STEPS.len());
    data.demo = None;
    let member = crate::store::MasterMember {
        master: 2,
        job: "1".into(),
        label: "Billing export".into(),
        stopped: false,
    };
    data.activity.job_limits.insert(member.master, 3);
    data.activity.members.insert(member.job.clone(), member);
    data.activity.unread.insert("1".into(), 1);
    data.kids = data.children_of_every_node();
    let mut screen = Screen::new(data);
    contains(&screen.render(110, 28), &["master 2", "1 unread"]);
    screen.press(Enter);
    contains(
        &screen.render(110, 28),
        &["╭ Jobs", "Billing export", "0/3 slots in use"],
    );
    screen.keys("/billing\n\n");
    contains(&screen.render(110, 28), &["╭ Agents", "master 2 › job 1"]);
    screen.press(Esc);
    assert_eq!(screen.nav.current(), Some(&Node::Master(2)));
}

fn check_store_recovery() {
    let mut screen = Screen::new(WatchData::default());
    screen.data.store = "/project/runs.db".into();
    screen.press(Enter);
    assert_eq!(screen.nav.current(), None);
    contains(
        &screen.render(98, 12),
        &["No runs yet", "store /project/runs.db", "watch --demo"],
    );
    screen.data.halts.push("skill missing".into());
    contains(&screen.render(80, 12), &["HALT skill missing"]);
    screen.data.halts.push("second".into());
    assert!(apply(&mut screen.data, Err("offline".into())).is_none());
    contains(&screen.render(80, 12), &["STORE offline", "retrying"]);
    let mut fresh = demo::sample(2);
    fresh.runs[0].status = "failed".into();
    fresh.runs[0].model = "custom".into();
    fresh.runs[1].final_message = Some(r#"{"count":1}"#.into());
    assert!(apply(&mut screen.data, Ok(fresh)).is_some());
    screen.nav.refresh(&screen.data);
    screen.keys("\n/#2\n ");
    let recovered = screen.render(80, 24);
    contains(&recovered, &["1 failed", r#"{"count":1}"#]);
    assert!(!recovered.contains("offline"));
}

fn check_compact_values() {
    assert_eq!(ellipsis("構築する仕事", 8), "構築す…");
    assert_eq!(ellipsis("a👩‍💻bcd", 4), "a👩‍💻…");
    assert_eq!(
        [950, 61_049, 999_999, 1_250_000].map(short_count),
        ["950", "61.0k", "999.9k", "1.2M"]
    );
    assert_eq!(
        [0.0, 0.0004, 0.0429, 12.349, 123.1].map(cost_text),
        ["$0", "<$0.001", "$0.042", "$12.34", "$123"]
    );
    assert_eq!([125_000, 3_725_000].map(duration_text), ["2m05s", "1h02m"]);
    let crumbs = ["home", "job 3", "orchestrator billing", "worker tests"].map(str::to_owned);
    assert_eq!(
        fit_crumbs(&crumbs, 40),
        ["…", "orchestrator billing", "worker tests"]
    );
    assert_eq!(fit_crumbs(&crumbs, 10), ["worker te…"]);
}

fn check_completed_parent() {
    let mut data = demo::sample(demo::BUILD);
    data.runs.iter_mut().find(|r| r.run == 4).unwrap().status = "completed".into();
    let mut screen = Screen::new(data);
    screen.keys("\na");
    assert_eq!(screen.nav.rows.len(), 2);
    let tree = screen.render(80, 24);
    assert!(!screen.data.is_live(&Node::Run(4)));
    let row = tree.lines().find(|row| row.contains("orch Word")).unwrap();
    assert!(row.contains("completed") && !row.contains('●'), "{row}");
    screen.keys("\n");
    contains(
        &screen.render(80, 24),
        &["1 live", "✓ completed", "CLI and tests"],
    );
    screen.keys("g\nj\n");
    let leaf = screen.render(80, 24);
    assert!(!leaf.contains("live"), "{leaf}");
}

fn check_delivered_job() {
    let mut data = demo::sample(STEPS.len());
    data.runs[0].status = "running".into();
    data.jobs[0].status = Some("wrapping_up".into());
    data.details.get_mut("1").unwrap().phase = Some("finished".into());
    assert_eq!(data.running_count(), 0);
    let mut screen = Screen::new(data);
    for width in [40, 80, 150] {
        let home = screen.render(width, 32);
        contains(&home, &["wrapping up", "9/9", "Merged"]);
        assert!(!home.contains('●'), "{home}");
    }
    screen.keys("a\na");
    let tree = screen.render(80, 32);
    contains(&tree, &["wrapping up", "0 at work", "worker [critic]"]);
    assert!(!tree.contains('●'), "{tree}");
}

fn check_unavailable_validation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(crate::packets::VALIDATION_FILE);
    for issue in ["missing", "invalid", "changed", "unreadable"] {
        match issue {
            "missing" => (),
            "unreadable" => {
                std::fs::remove_file(&path).unwrap();
                std::fs::create_dir(&path).unwrap();
            }
            _ => std::fs::write(&path, b"bad yaml").unwrap(),
        }
        let hash = (issue == "changed").then_some("original");
        let reason = crate::commands::watch::validation::read(&path, hash).err();
        assert_eq!(reason, Some(issue));
        let mut data = demo::sample(STEPS.len());
        let packet = &mut data.jobs[0].packets[0];
        packet.validation_issue = reason;
        packet.musts = None;
        packet.checks.clear();
        let mut screen = Screen::new(data);
        contains(
            &screen.render(80, 35),
            &["validation", issue, "Counts hidden"],
        );
        screen.keys("\n/#4\n\n");
        contains(&screen.pages(80), &["validation", issue, "Counts hidden"]);
    }
}

#[path = "workflow_tests.rs"]
mod workflow_tests;
