//! Provides a keyboard walkthrough, to support navigation without a terminal
//! so that refreshes and malformed trees cannot lose a selection or hang.

use super::*;
use ratatui::crossterm::event::KeyCode::*;

struct Screen {
    data: WatchData,
    nav: Nav,
}

impl Screen {
    fn new(data: WatchData) -> Self {
        Self {
            nav: Nav::new(&data),
            data,
        }
    }

    fn press(&mut self, key: KeyCode) {
        assert!(
            !self.nav.handle(key.into(), &mut self.data),
            "quit on {key:?}"
        );
    }

    fn keys(&mut self, keys: &str) {
        for c in keys.chars() {
            self.press(match c {
                '\n' => Enter,
                '\t' => Tab,
                _ => Char(c),
            });
        }
    }
}

/// Kept as a unit test: the interactive tree and key history have no pipe interface.
#[test]
fn filters_and_history_follow_visible_rows_across_refreshes() {
    use Node::*;
    let job = Job("1".into());
    let mut screen = Screen::new(demo::sample(demo::BUILD));
    screen.keys("\na");
    assert_eq!(screen.nav.selected_node(), Some(&Run(4)));
    assert_eq!(screen.nav.rows.len(), 2);
    screen.keys("/running");
    screen.press(Down);
    assert_eq!(screen.nav.selected_node(), Some(&Run(6)));
    screen.press(Enter);
    screen.keys("/-nothing");
    assert_eq!(screen.nav.selected_node(), None);
    screen.press(Esc);
    assert_eq!(screen.nav.selected_node(), Some(&Run(6)));

    screen.keys("/tEsT-tdd\n\n");
    assert_eq!(screen.nav.at, [job.clone(), Run(4), Run(6)]);
    assert!(!screen.nav.has_list());
    screen.nav.scroll = screen.nav.scroll.resized(34, 10);
    screen.keys("j]");
    screen.press(PageDown);
    assert_eq!(screen.nav.scroll.offset, 11);
    screen.nav.refresh(&screen.data);
    assert_eq!(screen.nav.scroll.resized(11, 10).offset, 1);
    screen.press(PageUp);
    screen.keys("[k");
    assert_eq!(screen.nav.scroll.offset, 0);
    screen.keys("h");
    assert_eq!(screen.nav.current(), Some(&job));
    assert_eq!(screen.nav.selected_node(), Some(&Run(6)));
    assert_eq!(screen.nav.rows.len(), 1);
    screen.press(Esc);
    screen.keys("^");
    assert_eq!(screen.nav.selected_node(), Some(&Lead("1".into())));
    screen.keys("/#4x");
    assert_eq!(screen.nav.selected_node(), None);
    screen.press(Backspace);
    screen.keys("\n\nG");
    assert_eq!(screen.nav.current(), Some(&Run(4)));
    assert_eq!(screen.nav.selected_node(), Some(&Run(6)));
    screen.nav.refresh(&demo::sample(2));
    assert_eq!(screen.nav.current(), Some(&job));
    screen.keys("g/nq?");
    let Screen { mut nav, mut data } = screen;
    assert_eq!(nav.filter.query, "nq?");
    assert_eq!(data.demo, Some(demo::BUILD));
    assert!(nav.handle(KeyEvent::new(Char('c'), KeyModifiers::CONTROL), &mut data));
    assert!(!nav.handle(Esc.into(), &mut data));
    assert!(nav.handle(Char('q').into(), &mut data));
    check_incomplete_tree(data);
}

fn check_incomplete_tree(mut data: WatchData) {
    use Node::*;
    let job = Job("1".into());
    // Include a standalone run, a missing job and a parent cycle.
    for run in &mut data.runs {
        run.parent = match run.run {
            6 => Some(6),
            5 => Some(99),
            1 => Some(2),
            2 => Some(1),
            _ => run.parent,
        };
        if run.run == 6 {
            run.job = None;
            run.model = "custom".into();
            run.model_reported = None;
            run.tokens_input = None;
            run.tokens_cache_read = None;
            run.tokens_output = None;
        }
        if run.run <= 2 {
            run.purpose = "freehand".into();
        }
    }
    let data = WatchData::new(data.runs, vec![], vec![], String::new());
    assert_eq!(data.children(None), [Run(6), job.clone()]);
    assert_eq!(data.kind(&Run(6)), Kind::Agent);
    let standalone = data.row_text(&Run(6)).unwrap();
    assert_eq!(
        [standalone.tokens, standalone.spend, standalone.hit],
        ["-"; 3]
    );
    assert_eq!(data.trail(&Run(5)), [job, Run(5)]);
    assert_eq!(data.kind(&Run(1)), Kind::Helper);
    assert_eq!(data.trail(&Run(1)), [Run(2), Run(1)]);
    assert_eq!(data.below(&Run(1)), [(Run(2), 1)]);
    let mut screen = Screen::new(data);
    assert!(screen.render(100, 24).contains("custom"));
    screen.press(Enter);
    assert!(screen.render(80, 24).contains("agent #6"));
    for step in ["helper", "helper-write"] {
        screen.data.runs[0].step = Some(step.into());
        assert_eq!(screen.data.kind(&Run(6)), Kind::Helper);
    }
    screen.data.runs[0].step = Some("review-validation".into());
    assert_eq!(screen.data.kind(&Run(6)), Kind::Decision);
    let approve = r#"{"approve":true,"reason":"Matched"}"#;
    let clipped = format!("{approve:<400}");
    for (state, message, expected) in [
        ("completed", approve, "Approve · Matched"),
        (
            "completed",
            r#"{"approve":false,"reason":"Missing evidence"}"#,
            "Reject · Missing evidence",
        ),
        ("failed", approve, "No verdict"),
        (
            "completed",
            r#"{"approve":true,"reason":"Attached","extra":1}"#,
            "Invalid review",
        ),
        (
            "completed",
            r#"{"approve":true,"reason":"  "}"#,
            "No reason",
        ),
        (
            "completed",
            "{\"approve\":true,\"reason\":\"a\nb\"}",
            "Invalid review",
        ),
        ("completed", &clipped, "Review preview incomplete"),
    ] {
        screen.data.runs[0].status = state.into();
        screen.data.runs[0].final_message = Some(message.into());
        let text = screen.render(80, 24);
        assert!(text.contains(expected), "{text}");
        assert_eq!(text.contains("Approve ·"), expected.starts_with("Approve"));
    }
}

#[path = "draw_tests.rs"]
mod draw_tests;
