//! Provides concise terminal copies of response previews, to support reading
//! decisions and file references so that raw events stay intact for `show`.

use serde_json::Value;

use crate::commands::decision::step;
use crate::store::RunRecord;

/// Show the point of internal decisions in the table. Their original
/// questions are still available in the detail title and run record.
pub(super) fn task(run: &RunRecord) -> Option<&'static str> {
    match run.step.as_deref()? {
        step::FIT_REQUEST => Some("Lead request"),
        step::FIT_JOB => Some("Task brief"),
        step::REVIEW_VALIDATION if run.label.is_none() => Some("Validation checks"),
        step::FIT_PROMPT => Some("Worker prompt"),
        step::COUNT_ORCHESTRATORS => Some("Split by feature"),
        "git-commit" => Some("Name the change"),
        _ => None,
    }
}

/// Only interpret the schemas of known steps. A caller's own question can
/// return any JSON, even fields that happen to have one of these names.
pub(super) fn answer(run: &RunRecord, text: &str) -> String {
    if run.purpose == "prompt-improve" {
        return format!("Rewritten prompt · super-code show {}", run.run);
    }
    if run.step.as_deref() == Some(step::REVIEW_VALIDATION) {
        return super::super::validation::review(run);
    }
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return text.to_owned();
    };
    match run.step.as_deref() {
        Some("git-commit") => value["subject"].as_str().unwrap_or(text).to_owned(),
        Some(step::COUNT_ORCHESTRATORS) => {
            let labels = value["orchestrators"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| item["label"].as_str())
                .collect::<Vec<_>>();
            if labels.is_empty() {
                text.to_owned()
            } else {
                labels.join(" · ")
            }
        }
        Some(step::FIT_JOB | step::FIT_REQUEST | step::FIT_PROMPT) => {
            if value["prompt"].is_string() {
                return format!("Rewritten prompt · super-code show {}", run.run);
            }
            let mut advice = match value["improve"].as_bool() {
                Some(false) => "Keep the original prompt.".to_owned(),
                Some(true) => "Rewrite recommended.".to_owned(),
                None => return text.to_owned(),
            };
            for reason in value["reasons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                advice.push_str(&format!(" · {}", reason.replace('_', " ")));
            }
            advice
        }
        _ => text.to_owned(),
    }
}

/// Display the labels of Markdown links instead of wrapping long absolute
/// paths. A preview can end in the middle of a link destination.
fn links(mut text: &str) -> String {
    let mut result = String::new();
    while let Some((before, rest)) = text.split_once('[') {
        result.push_str(before);
        let Some((label, url)) = rest
            .split_once("](")
            .filter(|(label, _)| !label.is_empty() && !label.contains(['[', ']']))
        else {
            result.push('[');
            text = rest;
            continue;
        };
        result.push_str(label);
        let mut depth = 1;
        let end = url.find(|c| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        let Some(end) = end else {
            result.push('…');
            return result;
        };
        text = &url[end + 1..];
    }
    result.push_str(text);
    result
}

pub(super) fn preview(text: &str) -> String {
    let mut code = false;
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|line| {
            if line.starts_with("```") {
                code = !code;
                return false;
            }
            !code && !line.is_empty()
        })
        .map(|line| {
            let heading = line.trim_start_matches('#');
            let line = heading.strip_prefix(' ').unwrap_or(line);
            let clean = links(line).replace("**", "").replace('`', "");
            if let Some(item) = clean
                .strip_prefix("- ")
                .or_else(|| clean.strip_prefix("* "))
            {
                format!("• {item}")
            } else {
                clean
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    if text.chars().count() >= 400 && !lines.ends_with('…') {
        lines.push('…');
    }
    lines
}

/// Keep each check on its own line, avoiding internal field names in the UI.
pub(super) fn checks(text: &str) -> String {
    text.split("  ")
        .map(|line| {
            let mut parts = line.splitn(3, ' ');
            let id = parts.next().unwrap_or("");
            let level = match parts.next() {
                Some("must") => "required",
                Some("negotiable") => "optional",
                _ => return line.to_owned(),
            };
            let status = match parts.next() {
                Some("pass") => "passed",
                Some("fail") => "failed",
                Some("none yet") => "pending",
                Some(other) => other,
                None => return line.to_owned(),
            };
            format!("{id} · {level} · {status}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}
