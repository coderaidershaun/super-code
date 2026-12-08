//! Provides the facts panel of `super-code watch`, one job or run as label and value,
//! to support a look at one agent so that its tokens and skills show in full.

use super::data::{PacketData, WatchData};
use super::nav::{Kind, Node};
use super::view::{
    Spent, counted, dash, duration_text, hit_text, model_of, short_count, short_model, spend_text,
    started_text, step_sentence,
};
use crate::store::RunRecord;

/// `a, b`, or `none` for an empty list.
fn list_text(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_owned()
    } else {
        items.join(", ")
    }
}

fn or_dash(value: Option<&String>) -> String {
    value.cloned().unwrap_or_else(dash)
}

/// `in 1.2k  cache-w 160.0k  cache-r 2.1M  out 30.5k  hit 92%`, `≈` in front
/// while a part is a tally; with no count, why there is none.
fn tokens_text(spent: &Spent) -> String {
    let Some(counts) = spent.tokens else {
        return match spent.uncounted {
            0 => dash(),
            _ => "none yet: the vendor reports tokens only when the run ends".to_owned(),
        };
    };
    let mut text = format!(
        "{}in {}  cache-w {}  cache-r {}  out {}  hit {}",
        if spent.has_tally { "≈ " } else { "" },
        short_count(counts.input),
        short_count(counts.cache_write),
        short_count(counts.cache_read),
        short_count(counts.output),
        hit_text(Some(counts)),
    );
    if spent.uncounted > 0 {
        text.push_str(&format!(
            "  + {} at work not counted yet",
            counted(spent.uncounted, "run", "runs")
        ));
    }
    text
}

/// Where a run's counts come from, said so a person can trust them.
fn counted_from(run: &RunRecord) -> String {
    match (run.tokens_from.as_deref(), run.status.as_str()) {
        (Some("turns"), "running") if run.vendor == "claude" => {
            "a tally of each model call so far; Claude tells a call's output only at the \
             end, so out stays low until then"
                .to_owned()
        }
        (Some("turns"), "running") => "a tally of each model call so far".to_owned(),
        (Some("turns"), _) => "a tally of each model call; the vendor gave no total".to_owned(),
        (Some("end"), _) => "the vendor's own total at the end".to_owned(),
        (_, "running") => format!("{} reports tokens only when the run ends", run.vendor),
        _ => format!("{} reported no tokens", run.vendor),
    }
}

/// `o1 Billing export  running  pattern fan-out+critic  musts 2/3  round 1`.
fn packet_text(packet: &PacketData) -> String {
    let mut text = format!("{} {}  {}", packet.id, packet.label, packet.status);
    let tag = packet.decided.as_ref().map(|decided| &decided.tag);
    if let Some(pattern) = tag.or(packet.pattern.as_ref()) {
        text.push_str(&format!("  pattern {pattern}"));
    }
    if let Some((passing, all)) = packet.musts {
        text.push_str(&format!("  musts {passing}/{all}"));
    }
    text.push_str(&format!("  round {}", packet.round));
    text
}

impl WatchData {
    /// The facts of the node in view, as label and value, in the order shown.
    pub fn facts(&self, node: &Node) -> Vec<(&'static str, String)> {
        match node {
            Node::Job(id) => self.job_facts(node, id),
            Node::Run(id) => self
                .run(*id)
                .map_or_else(Vec::new, |run| self.run_facts(node, run)),
        }
    }

    fn job_facts(&self, node: &Node, id: &str) -> Vec<(&'static str, String)> {
        let Some(job) = self.job(id) else {
            return Vec::new();
        };
        let spent = self.spent(node);
        let below = self.below(node);
        let running = below
            .iter()
            .filter(|(node, _)| match node {
                Node::Run(id) => self.run(*id).is_some_and(|run| run.status == "running"),
                Node::Job(_) => false,
            })
            .count();
        let mut facts = vec![
            (
                "status",
                job.status.clone().unwrap_or_else(|| {
                    "a job folder only: no packet has been made for it yet".to_owned()
                }),
            ),
            ("request", or_dash(job.request.as_ref())),
        ];
        if let Some(reason) = &job.stop_reason {
            facts.push(("stopped", reason.clone()));
        }
        facts.extend([
            (
                "agents",
                format!(
                    "{}, {} at work",
                    counted(below.len(), "run", "runs"),
                    running
                ),
            ),
            ("tokens", tokens_text(&spent)),
            ("spend", spend_text(&spent)),
            ("said", or_dash(job.said.as_ref())),
            ("base", or_dash(job.base.as_ref())),
        ]);
        for packet in &job.packets {
            facts.push(("packet", packet_text(packet)));
        }
        facts
    }

    /// The tokens line is the run's own; the line after it adds every run below.
    fn run_facts(&self, node: &Node, run: &RunRecord) -> Vec<(&'static str, String)> {
        let own = WatchData::own_spent(run);
        let mut facts = vec![
            (
                "run",
                format!(
                    "{}  {}  {}",
                    run.run,
                    run.purpose,
                    or_dash(run.label.as_ref())
                ),
            ),
            (
                "ran",
                format!(
                    "{} {} {}",
                    run.vendor,
                    short_model(model_of(run)),
                    run.effort
                ),
            ),
            (
                "state",
                format!(
                    "{}  {}  started {}",
                    run.status,
                    duration_text(run.elapsed_ms),
                    started_text(&run.started_at)
                ),
            ),
        ];
        if let Some(sentence) = step_sentence(run) {
            facts.push(("for", sentence));
            let answer = run
                .final_message
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty());
            facts.push((
                "answer",
                answer.map_or_else(
                    || "none yet".to_owned(),
                    |text| text.split_whitespace().collect::<Vec<_>>().join(" "),
                ),
            ));
        } else if run.step.is_none() && run.purpose == "system-1" {
            facts.push((
                "for",
                "A question asked without saying what it is for: no step was recorded with it."
                    .to_owned(),
            ));
        }
        if let Some(decided) = self
            .packet_of_run(run.run)
            .and_then(|packet| packet.decided.as_ref())
        {
            facts.push(("pattern", decided.reasons.clone()));
        }
        let job = run.job.as_deref().and_then(|job| self.job(job));
        if let (Kind::CleanUp, Some(job)) = (self.kind(&Node::Run(run.run)), job) {
            let plan = job
                .plan
                .clone()
                .unwrap_or_else(|| "not recorded yet".to_owned());
            facts.push(("plan", plan));
            let outcomes = match job.outcomes.is_empty() {
                true => "none recorded yet".to_owned(),
                false => job.outcomes.join(", "),
            };
            facts.push(("concerns", outcomes));
        }
        facts.extend([
            ("tokens", tokens_text(&own)),
            ("counted", counted_from(run)),
            ("spend", spend_text(&own)),
        ]);
        if !self.below(node).is_empty() {
            let all = self.spent(node);
            facts.push((
                "with below",
                format!("{}  spend {}", tokens_text(&all), spend_text(&all)),
            ));
        }
        facts.extend([
            ("skills given", list_text(&run.skills)),
            ("skills opened", list_text(&run.skills_read)),
            (
                "started by",
                match (run.parent, &run.job) {
                    (Some(parent), _) => format!("run {parent}"),
                    (None, Some(job)) => format!("a session or super-code, for job {job}"),
                    (None, None) => "a session".to_owned(),
                },
            ),
            ("packet", or_dash(run.packet.as_ref())),
        ]);
        let packet = run.packet.as_deref().and_then(|packet| {
            let job = self.job(run.job.as_deref()?)?;
            job.packets
                .iter()
                .find(|data| packet == data.id || packet.ends_with(&format!("/{}", data.id)))
        });
        if let Some(packet) = packet.filter(|packet| !packet.checks.is_empty()) {
            facts.push(("checks", packet.checks.join("  ")));
        }
        facts.extend([
            ("cwd", run.cwd.clone()),
            ("session", or_dash(run.session_id.as_ref())),
            (
                "said last",
                run.final_message
                    .as_deref()
                    .and_then(|message| message.lines().find(|line| !line.trim().is_empty()))
                    .map_or_else(dash, str::to_owned),
            ),
        ]);
        facts
    }
}
