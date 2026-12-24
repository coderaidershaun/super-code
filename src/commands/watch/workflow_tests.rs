//! Provides workflow and accessibility checks, to support a readable terminal
//! so that progress is clear with or without color.

use super::*;
use crate::commands::watch::workflow::{STEPS, job_lines};
use ratatui::style::Color::Indexed;

/// Kept as a unit test: terminal span styles are absent from plain output.
#[test]
fn pending_current_completed_and_paused_stages_have_distinct_marks() {
    let mut data = demo::sample(demo::BUILD);
    for (status, done) in [
        ("confirmed", 3),
        ("running", 3),
        ("ended", 4),
        ("merged", 5),
        ("verified", 6),
        ("cleaning", 6),
        ("awaiting_delivery", 7),
        ("finished", 8),
    ] {
        data.jobs[0].status = Some(status.into());
        if status == "ended" {
            data.jobs[0].packets[0].status = "done_with_shortfalls".into();
        }
        for (i, line) in job_lines(&data, "1", 36).iter().skip(1).enumerate() {
            let mark = &line.spans[0];
            let expected = match i.cmp(&done) {
                std::cmp::Ordering::Less => ("✓ ", 114),
                std::cmp::Ordering::Equal if matches!(status, "ended" | "awaiting_delivery") => {
                    ("◇ ", 220)
                }
                std::cmp::Ordering::Equal => ("▶ ", 220),
                std::cmp::Ordering::Greater => ("○ ", 245),
            };
            assert_eq!(
                (mark.content.as_ref(), mark.style.fg),
                (expected.0, Some(Indexed(expected.1))),
                "{status}"
            );
            assert!(line.width() <= 36 && !line.to_string().contains('…'));
        }
        let wide = job_lines(&data, "1", 76);
        assert_eq!(wide.len(), 5);
        assert!(
            wide.iter()
                .all(|line| line.width() <= 76 && !line.to_string().contains('…'))
        );
    }
    data.jobs[0].status = Some("ended".into());
    data.jobs[0].packets[0].status = "unfinished".into();
    let paused = job_lines(&data, "1", 76);
    contains(&paused[0].to_string(), &["Paused at Build"]);
    contains(&paused[4].to_string(), &["■ 4 Build"]);

    data.details.entry("1".into()).or_default().phase = Some("merged".into());
    data.jobs[0].status = Some("failed".into());
    contains(
        &job_lines(&data, "1", 76)[0].to_string(),
        &["Paused at Build"],
    );

    // Inspecting a delivered job can lock its folder. The receipt still stands.
    data.details.entry("1".into()).or_default().phase = Some("finished".into());
    for (receipt, note) in [
        ("merged", "Merged"),
        ("kept", "Branch kept locally"),
        ("pr_merged", "Pull request merged"),
    ] {
        data.details.get_mut("1").unwrap().delivered = Some(receipt.into());
        for state in ["busy", "stopping", "wrapping_up"] {
            data.jobs[0].status = Some(state.into());
            contains(&job_lines(&data, "1", 76)[0].to_string(), &["8/8", note]);
        }
    }
}

/// Kept as a unit test: the offline walkthrough's keys and panels require a frame.
#[test]
fn a_demo_can_be_browsed_filtered_and_expanded_on_short_terminals() {
    let mut screen = Screen::new(demo::sample(demo::BUILD));
    screen.keys("pppp");
    for done in 0..=STEPS.len() {
        for width in [40, 80, 120] {
            let text = screen.render(width, 24);
            contains(&text, &["DEMO", &format!("{done}/8")]);
            for (name, description) in STEPS {
                contains(&text, &[name, description]);
            }
            assert!(!text.contains("code-comments"));
        }
        screen.keys("n");
    }
    screen.keys("ppppp\na");
    contains(
        &screen.render(80, 24),
        &["Open only", "2 live", "CLI and tests", "≈14.2k"],
    );
    screen.keys("/notfound");
    contains(&screen.render(80, 24), &["No matches", "Enter apply"]);
    screen.press(Esc);
    screen.press(Esc);
    screen.press(Tab);
    let full = screen.render(80, 18);
    assert!(!full.contains("╭ Agents"));
    contains(&full, &["Tab restore", "≈49.7k total", "0/2"]);
    screen.keys("\t?");
    contains(&screen.render(40, 10), &["Watch help", "scroll"]);
    screen.keys("G");
    contains(&screen.render(40, 10), &["p/n changes stage"]);
    screen.press(Esc);
    screen.keys("G\n");
    let leaf = screen.render(80, 24);
    contains(
        &leaf,
        &[
            "worker #6",
            "skills (2)",
            "✓code-comments, test-tdd",
            "Run details",
        ],
    );
    assert!(screen.nav.scroll.room > 10 && !leaf.contains("No child"));
}
