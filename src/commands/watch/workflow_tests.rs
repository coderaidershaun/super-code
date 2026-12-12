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
