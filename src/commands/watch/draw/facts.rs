//! Provides the facts panel of `super-code watch`, one job or run as label and value,
//! to support a look at one agent so that its tokens and skills show in full.

use super::data::{PacketData, WatchData};
use super::nav::{Kind, Node};
use super::view::{
    Spent, counted, dash, duration_text, hit_text, model_of, short_count, short_model, skills_of,
    spend_text, started_text, step_sentence, total_text,
};
use crate::commands::chosen;
use crate::store::RunRecord;

/// The label of the line that heads the facts of the choices made.
pub(super) const DECISIONS: &str = "Decisions";
pub(super) const USAGE: &str = "Usage";
pub(super) const DETAILS: &str = "Run details";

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

/// Total tokens include cache traffic. The next line accounts for it.
fn tokens_text(spent: &Spent) -> String {
    let Some(counts) = spent.tokens else {
        return match spent.uncounted {
            0 => dash(),
            _ => "waiting for the vendor".to_owned(),
        };
    };
    let mut text = format!(
        "{} total  ·  {} in  ·  {} out",
        total_text(spent),
        short_count(counts.input),
        short_count(counts.output),
    );
    if spent.uncounted > 0 {
        text.push_str(&format!(
            "  + {} not counted yet",
            counted(spent.uncounted, "run", "runs")
        ));
    }
    text
}

fn usage(spent: &Spent, run: Option<&RunRecord>) -> Vec<(&'static str, String)> {
    let tokens = match run {
        Some(run) if spent.tokens.is_none() => counted_from(run),
        _ => tokens_text(spent),
    };
    let mut facts = vec![("tokens", tokens)];
    if let Some(tokens) = spent.tokens
        && (tokens.cache_read > 0 || tokens.cache_write > 0)
    {
        facts.push((
            "cache",
            format!(
                "{} read  ·  {} written  ·  {} hit",
                short_count(tokens.cache_read),
                short_count(tokens.cache_write),
                hit_text(Some(tokens)),
            ),
        ));
    }
    if let Some(run) = run.filter(|_| spent.has_tally && spent.tokens.is_some()) {
        facts.push(("estimate", counted_from(run)));
    }
    if spent.cost_usd.is_some() {
        facts.push(("spend", spend_text(spent)));
    }
    facts
}

/// Where a run's counts come from, said so a person can trust them.
fn counted_from(run: &RunRecord) -> String {
    match (run.tokens_from.as_deref(), run.status.as_str()) {
        (Some("turns"), "running") if run.vendor == "claude" => {
            "Live estimate. Claude reports full output at the end.".to_owned()
        }
        (Some("turns"), "running") => "Live estimate from each model call.".to_owned(),
        (Some("turns"), _) => {
            "Uses model call estimates where final counts are missing.".to_owned()
        }
        (Some("end"), _) => "Final vendor total.".to_owned(),
        (_, "running") => "Waiting for the vendor.".to_owned(),
        _ => format!("{} reported no tokens.", run.vendor),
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
            Node::Master(id) => self.master_facts(*id),
            Node::Job(id) => self.job_facts(node, id),
            Node::Lead(id) => self.lead_facts(id),
            Node::Run(id) => self
                .current(*id)
                .map_or_else(Vec::new, |run| self.run_facts(node, run)),
        }
    }

    fn lead_facts(&self, id: &str) -> Vec<(&'static str, String)> {
        let mut facts = vec![("status", "interactive session".into())];
        if let Some(mail) = self.pending_mail(id) {
            facts.push(mail);
        }
        if let Some(lead) = self.lead(id) {
            let mut description = lead.vendor.clone();
            if let Some(model) = &lead.model {
                description.push_str(&format!(" · {model}"));
            }
            if let Some(effort) = &lead.effort {
                description.push_str(&format!(" · {effort} effort"));
            }
            facts.push(("model", description));
            if let Some(session) = &lead.session_id {
                facts.push(("session", session.clone()));
            }
            facts.push(("assigned", list_text(&lead.skills)));
        }
        if let Some(job) = self.job(id) {
            facts.push(("request", or_dash(job.request.as_ref())));
        }
        facts.push(("usage", "The host session reports its own usage.".into()));
        facts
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
                Node::Run(id) => self
                    .current(*id)
                    .is_some_and(|run| self.run_state(run) == "running"),
                _ => false,
            })
            .count();
        let mut facts = vec![(
            "status",
            job.status.clone().unwrap_or_else(|| "preparing".to_owned()),
        )];
        if let Some(member) = self.activity.members.get(id) {
            facts.push(("master", format!("{} · {}", member.master, member.label)));
        }
        if let Some(run) = self.activity.lead(id)
            && self
                .run(run)
                .is_some_and(|lead| self.run_state(lead) == "running")
        {
            facts.push(("code-lead", format!("super-code message {run} <TEXT>")));
        }
        if let Some(mail) = self.pending_mail(id) {
            facts.push(mail);
        }
        if let Some((run, reason)) = self
            .details
            .get(id)
            .and_then(|details| details.interruption)
        {
            facts.push(("interruption", format!("{} · run {run}", reason.as_str())));
            facts.push(("downtime", format!("super-code downtime {id}")));
        }
        if job.status.as_deref() == Some("unavailable") {
            facts.push(("folder", "Cannot inspect the job folder lock.".into()));
        }
        if job.status.as_deref() == Some("not_applied") {
            facts.push(("resume", format!("super-code clean {id}")));
        }
        if let Some(reason) = &job.stop_reason {
            facts.push(("stopped", reason.clone()));
        }
        for packet in &job.packets {
            if let Some(issue) = packet.validation_issue {
                facts.push((
                    "validation",
                    format!("{} · {issue}. Counts hidden.", packet.id),
                ));
            }
            if packet.status == "done_with_shortfalls" {
                facts.push((
                    "shortfall",
                    format!("{} · {} has unmet optional checks", packet.id, packet.label),
                ));
            }
        }
        for outcome in &job.outcomes {
            if let Some(concern) = outcome.strip_suffix(" not-done") {
                facts.push(("shortfall", format!("Review · {concern} left unchanged")));
            }
        }
        let visible: usize = below
            .iter()
            .map(|(node, _)| match node {
                Node::Run(run) => self.activity.recovery.turns(*run).len(),
                _ => 0,
            })
            .sum();
        let total = self.usage.get(id).map_or(visible, |usage| usage.runs);
        let mut agents = format!("{}, {} at work", counted(total, "run", "runs"), running);
        if total > visible {
            agents.push_str(&format!(" · {visible} shown"));
        }
        if visible > below.len() {
            agents.push_str(&format!(
                " · {} shown",
                counted(below.len(), "agent", "agents")
            ));
        }
        facts.push(("agents", agents));
        facts.extend(usage(&spent, None));
        facts.push(("request", or_dash(job.request.as_ref())));
        if let Some(said) = &job.said {
            facts.push(("approval", said.clone()));
        }
        if let Some(base) = &job.base {
            facts.push(("base", base.clone()));
        }
        for packet in &job.packets {
            facts.push(("packet", packet_text(packet)));
        }
        if job.policy_hash.is_some() || !job.packets.is_empty() {
            facts.push((DECISIONS, String::new()));
            facts.push(("policy", chosen::short(job.policy_hash.as_deref())));
        }
        for packet in &job.packets {
            let pattern = packet
                .decided
                .as_ref()
                .map_or("not recorded", |decided| decided.by_step.as_str());
            facts.push((
                "pattern",
                format!(
                    "{} {pattern}; step-ups {}",
                    packet.id,
                    chosen::step_ups_text(&packet.step_ups)
                ),
            ));
        }
        facts
    }

    fn pending_mail(&self, job: &str) -> Option<(&'static str, String)> {
        let count = self.activity.unread.get(job)?;
        Some((
            "inbox",
            format!("{count} unread · super-code inbox --lead {job}"),
        ))
    }

    /// The `Decisions` part of a run's facts: what the program recorded of
    /// each choice, and beside it, marked, what an agent said.
    fn decision_facts(&self, run: &RunRecord) -> Vec<(&'static str, String)> {
        let mut facts = vec![(DECISIONS, String::new())];
        if let Some(packet) = self.packet_of_run(run.run) {
            match &packet.decided {
                Some(decided) => facts.extend([
                    ("pattern", decided.by_step.clone()),
                    ("additions", decided.adds.clone()),
                    ("it said", decided.reason.clone()),
                ]),
                None => facts.push(("pattern", "not recorded yet".to_owned())),
            }
            facts.push(("step-ups", chosen::step_ups_text(&packet.step_ups)));
        }
        facts.extend([
            (
                "tier",
                format!("{} {}", chosen::tier_of(run), chosen::ran_text(run)),
            ),
            ("chosen", chosen::chosen_from(run)),
            ("skills", chosen::skills_text(run)),
            ("role", or_dash(run.role.as_ref())),
        ]);
        if let Some(why) = &run.why {
            facts.push(("it said why", why.clone()));
        }
        let took = self
            .jobs
            .iter()
            .flat_map(|job| &job.packets)
            .flat_map(|packet| &packet.step_ups)
            .find(|step_up| {
                step_up
                    .taken_by
                    .is_some_and(|id| self.activity.recovery.current(id) == run.run)
            });
        if let Some(step_up) = took {
            facts.push((
                "step-up",
                format!(
                    "took {}",
                    chosen::step_ups_text(std::slice::from_ref(step_up))
                ),
            ));
        }
        if let Some(earlier) = run.resumed_from {
            facts.push(("resume", format!("resumes run {earlier}")));
        }
        let job = run.job.as_deref().and_then(|job| self.job(job));
        facts.push((
            "policy",
            chosen::short(job.and_then(|job| job.policy_hash.as_deref())),
        ));
        facts
    }

    /// Show assigned skills first, then only the sections this run has recorded.
    fn run_facts(&self, node: &Node, run: &RunRecord) -> Vec<(&'static str, String)> {
        let own = self.agent_spent(run.run);
        let (assigned, files) = skills_of(run, self.turns(run.run));
        let mut facts = vec![
            (
                "status",
                format!(
                    "{}  ·  {}",
                    super::view::state_label(self.run_state(run)),
                    duration_text(self.active_ms(run.run))
                ),
            ),
            (
                "model",
                format!(
                    "{}  ·  {}  ·  {} effort",
                    run.vendor,
                    short_model(model_of(run)),
                    run.effort
                ),
            ),
            ("assigned", list_text(&assigned)),
        ];
        if self.run_state(run) == "wrapping_up" {
            facts.push((
                "waiting",
                "Work recorded. Waiting for this agent to exit.".into(),
            ));
        }
        if self.activity.missing_recorders.contains(&run.run) {
            facts.push((
                "recorder",
                "Missing. The vendor may still be working. Keep its checkout.".into(),
            ));
        }
        if let Some(reason) = run.interruption {
            facts.push(("interruption", reason.as_str().to_owned()));
        }
        let history = &self.activity.recovery;
        let turns = history.turns(run.run);
        if turns.len() > 1 {
            let ids = turns
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(" → ");
            facts.push((
                "turns",
                format!("agent {} · runs {ids}", history.agent(run.run)),
            ));
            for id in turns {
                if let Some(pause) = history.pauses.get(id)
                    && let Some(ms) = pause.downtime_ms
                {
                    facts.push((
                        "downtime",
                        format!(
                            "{} · {} after run {id}",
                            pause.reason.as_str(),
                            duration_text(ms)
                        ),
                    ));
                }
            }
        }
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
                "An agent asked a question without recording the step.".to_owned(),
            ));
        } else if let Some(why) = &run.why {
            facts.push(("task", why.clone()));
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
        if (run.step.is_none() || crate::commands::run::is_helper_step(run.step.as_deref()))
            && let Some(message) = run
                .final_message
                .as_deref()
                .filter(|s| !s.trim().is_empty())
        {
            facts.push(("reply preview", message.to_owned()));
        }
        facts.push((USAGE, String::new()));
        facts.extend(usage(&own, Some(run)));
        if !self.children(Some(node)).is_empty() {
            let all = self.spent(node);
            let mut combined = tokens_text(&all);
            if all.cost_usd.is_some() {
                combined.push_str(&format!("  ·  {} spent", spend_text(&all)));
            }
            facts.push(("incl. children", combined));
        }
        facts.extend([
            (DETAILS, String::new()),
            ("run", format!("{}  ·  {}", run.run, run.purpose)),
            ("started", started_text(&run.started_at)),
            (
                "started by",
                match (run.parent, &run.job) {
                    (Some(parent), _) => format!("run {parent}"),
                    (None, Some(job)) => format!("job {job}"),
                    (None, None) => "a session".to_owned(),
                },
            ),
        ]);
        if let Some(packet) = &run.packet {
            facts.push(("packet", packet.clone()));
        }
        let packet = run.packet.as_deref().and_then(|packet| {
            let job = self.job(run.job.as_deref()?)?;
            job.packets.iter().find(|data| packet == data.id)
        });
        if let Some(issue) = packet.and_then(|p| p.validation_issue) {
            facts.push(("validation", format!("{issue}. Counts hidden.")));
        }
        if let Some(packet) = packet.filter(|packet| !packet.checks.is_empty()) {
            facts.push(("checks", packet.checks.join("  ")));
        }
        facts.push(("folder", run.cwd.clone()));
        if let Some(session) = &run.session_id {
            facts.push(("session", session.clone()));
        }
        if !run.native_session_ids.is_empty() {
            facts.push(("native sessions", list_text(&run.native_session_ids)));
        }
        if !files.is_empty() {
            facts.push(("files opened", list_text(&files)));
        }
        if run.step.is_none() {
            facts.extend(self.decision_facts(run));
        }
        facts
    }
}
