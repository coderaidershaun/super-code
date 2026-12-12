//! Provides terminal tests of the workflow, to support a job preview so that
//! each milestone and its color follow the recorded evidence.

use super::with_pattern;
use crate::commands::watch::data::WatchData;

/// Kept as a unit test: the colors and widths of individual terminal spans
/// cannot be checked through the plain-text interface.
#[test]
fn workflow_marks_the_next_stage_without_claiming_blocked_work_is_live() {
    use crate::commands::watch::workflow::job_lines;
    use ratatui::style::Color;
    let mut data = with_pattern();
    let colors = |data: &WatchData| {
        job_lines(data, "1", 36)
            .into_iter()
            .skip(1)
            .map(|line| {
                assert!(
                    line.width() <= 36 && !line.to_string().contains('…'),
                    "{line}"
                );
                let dot = &line.spans[0];
                assert_eq!(dot.content, "● ");
                dot.style.fg.unwrap()
            })
            .collect::<Vec<_>>()
    };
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
        data.jobs[0].status = Some(status.to_owned());
        if status == "ended" {
            data.jobs[0].packets[0].status = "done_with_shortfalls".to_owned();
        }
        let mut expected = vec![Color::Indexed(245); 8];
        expected[..done].fill(Color::Indexed(114));
        if done < 8 {
            expected[done] = Color::Indexed(220);
        }
        assert_eq!(colors(&data), expected, "{status}");
        let wide = job_lines(&data, "1", 76);
        assert_eq!(wide.len(), 5);
        assert!(
            wide.iter()
                .all(|line| line.width() <= 76 && !line.to_string().contains('…'))
        );
    }
    data.jobs[0].status = Some("ended".to_owned());
    data.jobs[0].packets[0].status = "unfinished".to_owned();
    assert!(!colors(&data).contains(&Color::Indexed(220)));
    assert!(
        job_lines(&data, "1", 76)[0]
            .to_string()
            .contains("Paused at Build")
    );
    data.jobs[0].status = Some("written".to_owned());
    data.jobs[0].packets.clear();
    assert_eq!(colors(&data)[0], Color::Indexed(220));
    data.details.entry("1".into()).or_default().brief = true;
    assert_eq!(colors(&data)[1], Color::Indexed(220));
    data.details.get_mut("1").unwrap().planned = true;
    assert_eq!(colors(&data)[2], Color::Indexed(220));
}

/// Kept as a unit test: a terminal backend can exercise the demo's keys,
/// scroll offsets and the actual positions of text on a narrow screen.
#[test]
fn every_demo_stage_and_its_agents_can_be_read_offline() {
    use super::{Key, Nav, Node, opened, pages, screen};
    use crate::commands::watch::{demo, workflow::STEPS};
    for done in 0..=STEPS.len() {
        let data = demo::sample(done);
        assert_eq!(
            demo::next(done, Key::PreviousStage),
            Some(done.saturating_sub(1))
        );
        assert_eq!(
            demo::next(done, Key::NextStage),
            Some((done + 1).min(STEPS.len()))
        );
        let nav = Nav::default().refreshed(&data);
        for width in [40, 80, 120] {
            let lines = screen(&data, &nav, width, 24).join("\n");
            assert!(
                lines.contains("DEMO") && lines.contains(&format!("{done}/8")),
                "{lines}"
            );
            for (name, description) in STEPS {
                assert!(
                    lines.contains(name) && lines.contains(description),
                    "{lines}"
                );
            }
            assert!(!lines.contains("code-comments"));
        }
    }
    let mut data = demo::sample(STEPS.len());
    let job = Node::Job("1".into());
    let job_view = opened(std::slice::from_ref(&job), &[]);
    let table = screen(&data, &job_view, 80, 28).join("\n");
    assert!(
        table.contains("lead codex") && table.contains("p/n stage"),
        "{table}"
    );
    assert!(!table.contains("agent-prompt-validation") && !table.contains("code-comments"));
    let opened_run = |id| opened(&[job.clone(), Node::Run(id)], &[]);
    let decision = screen(&data, &opened_run(2), 80, 24).join("\n");
    assert!(
        decision.contains("answer         Word counter"),
        "{decision}"
    );
    let keep = screen(&data, &opened_run(5), 80, 24).join("\n");
    assert!(keep.contains("Keep the original prompt."), "{keep}");
    let commit = screen(&data, &opened_run(7), 80, 24).join("\n");
    assert!(
        commit.contains("answer         Count words from standard input"),
        "{commit}"
    );
    data.runs.iter_mut().find(|r| r.run==6).unwrap().final_message =
        Some("### Changes\n\n- **[words.py](file:///a/long/path(x)/words.py)** counts words.\n- [tests](file:///truncated".to_owned());
    let worker = pages(&data, opened_run(6), 80, 24);
    assert!(
        worker.contains("skills (2)") && worker.contains("✓code-comments, test-tdd"),
        "{worker}"
    );
    assert!(
        worker.contains("• words.py counts words.") && worker.contains("• tests…"),
        "{worker}"
    );
    assert!(worker.contains("M1 · required · passed") && worker.contains("M2 · required · passed"));
    assert!(
        !worker.contains("tier standard")
            && !worker.contains("file:///")
            && !worker.contains("Workflow")
    );
}
