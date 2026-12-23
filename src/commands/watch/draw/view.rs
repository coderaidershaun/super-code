//! Provides the texts of `super-code watch`: rows, crumbs and tree guides, to
//! support the screen and its tests so that a figure is written one way everywhere.

use ratatui::{style::Style, text::Span};

use super::data::{Tokens, WatchData, is_tally, tokens_of};
use super::nav::{Kind, Nav, Node};
use crate::store::RunRecord;

/// What the home screen says when the store holds no run of the project.
pub(in crate::commands::watch) const NO_RUN: &str = "No runs yet for this project.\nStart a job in another terminal or try super-code watch --demo.";

/// One row of a screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowText {
    pub kind: Kind,
    /// The job's number, or the run's label, else its purpose.
    pub name: String,
    /// An orchestrator's pattern and additions, `fan-out+critic`, shown after its name.
    pub pattern: Option<String>,
    /// The word in front of the name in place of the kind's: a decision's step.
    pub word: Option<&'static str>,
    pub state: String,
    /// The row, or a run below it, is at work.
    pub is_live: bool,
    /// The model that ran, without `claude-`, else `-`.
    pub model: String,
    /// A run's length, or when a job's first run started.
    pub time: String,
    /// Every token, `≈` in front while a part of it is a tally of model calls.
    pub tokens: String,
    pub spend: String,
    pub hit: String,
    /// The run's number and purpose, or the job's request.
    pub detail: String,
    /// The number assigned, including skills the run has not opened.
    pub skill_count: Option<usize>,
}

/// What a node and every run below it spent, as far as the store knows.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Spent {
    pub tokens: Option<Tokens>,
    /// A part of the tokens is a tally of model calls, not a vendor's total.
    pub has_tally: bool,
    /// Runs at work whose vendor gives no count before the end.
    pub uncounted: usize,
    pub cost_usd: Option<f64>,
    /// Runs with no cost, so the cost is a floor.
    pub uncosted: usize,
}

impl Spent {
    fn add(&mut self, run: &RunRecord) {
        match tokens_of(run) {
            Some(tokens) => {
                self.tokens = Some(self.tokens.unwrap_or_default().plus(tokens));
                self.has_tally |= is_tally(run);
            }
            None if run.status == "running" => self.uncounted += 1,
            None => {}
        }
        match run.cost_usd {
            Some(cost) => *self.cost_usd.get_or_insert(0.0) += cost,
            None => self.uncosted += 1,
        }
    }
}

pub(in crate::commands::watch) fn dash() -> String {
    "-".to_owned()
}

/// `950`, `61.0k`, `1.2M`. Counts are cut, not rounded, so `999999` never
/// shows as `1000.0k`.
pub(in crate::commands::watch) fn short_count(count: u64) -> String {
    if count < 1_000 {
        count.to_string()
    } else if count < 1_000_000 {
        let tenths = count / 100;
        format!("{}.{}k", tenths / 10, tenths % 10)
    } else {
        let tenths = count / 100_000;
        format!("{}.{}M", tenths / 10, tenths % 10)
    }
}

/// `90%`, or `–` when there was no prompt token.
pub(in crate::commands::watch) fn hit_text(tokens: Option<Tokens>) -> String {
    match tokens {
        None => dash(),
        Some(tokens) => tokens
            .hit_percent()
            .map_or_else(|| "–".to_owned(), |percent| format!("{percent}%")),
    }
}

/// `$0.004`, `$0.420`, `$12.34`, `$123`, `<$0.001`, or `$0`. Cut, not rounded.
pub(in crate::commands::watch) fn cost_text(usd: f64) -> String {
    // A cost is never near the largest count; `as` turns a negative one to 0.
    let nanodollars = (usd.max(0.0) * 1e9) as u64;
    let mills = nanodollars / 1_000_000;
    match mills {
        0 if nanodollars == 0 => "$0".to_owned(),
        0 => "<$0.001".to_owned(),
        1..1_000 => format!("$0.{mills:03}"),
        1_000..100_000 => format!("${}.{:02}", mills / 1_000, mills % 1_000 / 10),
        _ => format!("${}", mills / 1_000),
    }
}

/// `≈1.2M` while a part is a tally, `-` with no count.
pub(in crate::commands::watch) fn total_text(spent: &Spent) -> String {
    match spent.tokens {
        None => dash(),
        Some(tokens) if spent.has_tally => format!("≈{}", short_count(tokens.total())),
        Some(tokens) => short_count(tokens.total()),
    }
}

/// `$0.420`, `≥$0.420` when a run below has no cost yet, `-` with none.
pub(in crate::commands::watch) fn spend_text(spent: &Spent) -> String {
    match spent.cost_usd {
        None => dash(),
        Some(cost) if spent.uncosted > 0 => format!("≥{}", cost_text(cost)),
        Some(cost) => cost_text(cost),
    }
}

/// `41s`, `2m05s`, `1h02m`.
pub(in crate::commands::watch) fn duration_text(milliseconds: i64) -> String {
    let seconds = milliseconds.max(0) / 1_000;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m{:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h{:02}m", seconds / 3_600, seconds % 3_600 / 60)
    }
}

/// `2026-11-10T09:05:00.000Z` as `2026-11-10 09:05`. Other text stays as it is.
pub(in crate::commands::watch) fn started_text(started_at: &str) -> String {
    match (
        started_at.get(..10),
        started_at.get(10..11),
        started_at.get(11..16),
    ) {
        (Some(date), Some("T"), Some(time)) => format!("{date} {time}"),
        _ => started_at.to_owned(),
    }
}

/// `11-10 09:05`, short enough for a row.
fn short_started(started_at: &str) -> String {
    let full = started_text(started_at);
    full.get(5..)
        .filter(|_| full != started_at)
        .map_or(full.clone(), str::to_owned)
}

pub(in crate::commands::watch) fn short_model(model: &str) -> &str {
    model.strip_prefix("claude-").unwrap_or(model)
}

/// The model the vendor reported, else the one the run was started with.
pub(in crate::commands::watch) fn model_of(run: &RunRecord) -> &str {
    run.model_reported.as_deref().unwrap_or(&run.model)
}

/// `1 job`, `2 jobs`.
pub(in crate::commands::watch) fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The mark in front of a skill the run opened, for a screen without colour
/// and for `watch --once`.
pub(in crate::commands::watch) const OPENED: &str = "✓";

/// Each given skill, and whether a tool call of the run named a file of it.
pub(in crate::commands::watch) fn skills_of(run: &RunRecord) -> Vec<(String, bool)> {
    run.skills
        .iter()
        .map(|skill| {
            let opened = run
                .skills_read
                .iter()
                .any(|file| file.split('/').next() == Some(skill.as_str()));
            (skill.clone(), opened)
        })
        .collect()
}

/// The word for the step of the workflow a decision belongs to, in place of
/// `decision`; `None` for a run that is no decision of a known step.
pub(in crate::commands::watch) fn step_word(run: &RunRecord) -> Option<&'static str> {
    use crate::commands::decision::step;
    match run.step.as_deref()? {
        "git-commit" => Some("commit"),
        step::FIT_REQUEST | step::FIT_JOB | step::FIT_PROMPT => {
            Some(if run.purpose == "prompt-improve" {
                "rewrite"
            } else {
                "check"
            })
        }
        step::COUNT_ORCHESTRATORS => Some("plan"),
        step::ASK => Some("question"),
        _ => None,
    }
}

/// What a decision is for and what its answer was used for, in a sentence.
pub(in crate::commands::watch) fn step_sentence(run: &RunRecord) -> Option<String> {
    use crate::commands::decision::step;
    let fit = |what: &str, who: &str| match run.purpose.as_str() {
        "prompt-improve" => format!("Rewrites {what} for {who}."),
        _ => format!("Checks whether {what} needs a rewrite for {who}."),
    };
    Some(match run.step.as_deref()? {
        "git-commit" => "Suggests a subject for the verified changes.".to_owned(),
        step::FIT_REQUEST => fit("your request", "the lead"),
        step::FIT_JOB => fit("the brief", "its orchestrator"),
        step::FIT_PROMPT => fit("this prompt", "its agent"),
        step::COUNT_ORCHESTRATORS => "Names one orchestrator per feature in the brief.".to_owned(),
        step::ASK => "Answers an agent’s question in the requested format.".to_owned(),
        _ => return None,
    })
}

/// `run 12  freehand`.
fn run_detail(run: &RunRecord) -> String {
    format!("run {}  {}", run.run, run.purpose)
}

impl WatchData {
    /// What `node` and every run below it spent.
    pub fn spent(&self, node: &Node) -> Spent {
        let mut spent = Spent::default();
        let own = match node {
            Node::Run(id) => self.run(*id),
            Node::Job(_) | Node::Lead(_) => None,
        };
        let below = self.below(node);
        let runs = below.iter().filter_map(|(node, _)| match node {
            Node::Run(id) => self.run(*id),
            Node::Job(_) | Node::Lead(_) => None,
        });
        for run in own.into_iter().chain(runs) {
            spent.add(run);
        }
        spent
    }

    /// What the run itself spent, without the runs below it.
    pub fn own_spent(run: &RunRecord) -> Spent {
        let mut spent = Spent::default();
        spent.add(run);
        spent
    }

    /// True while the node or a run below it is at work.
    pub fn is_live(&self, node: &Node) -> bool {
        let running = |node: &Node| match node {
            Node::Run(id) => self.run(*id).is_some_and(|run| run.status == "running"),
            Node::Job(_) | Node::Lead(_) => false,
        };
        running(node) || self.below(node).iter().any(|(node, _)| running(node))
    }

    /// The row of `node`, `None` when the data does not hold it.
    pub fn row_text(&self, node: &Node) -> Option<RowText> {
        match node {
            Node::Job(id) => {
                let job = self.job(id)?;
                let spent = self.spent(node);
                let first = self.runs.iter().rfind(|run| run.job.as_deref() == Some(id));
                Some(RowText {
                    kind: Kind::Job,
                    name: job.id.clone(),
                    pattern: None,
                    word: None,
                    state: super::workflow::state(job).to_owned(),
                    is_live: self.is_live(node),
                    model: self
                        .lead(id)
                        .and_then(|lead| lead.model.as_deref())
                        .map_or_else(dash, |model| short_model(model).to_owned()),
                    time: first.map_or_else(dash, |run| short_started(&run.started_at)),
                    tokens: total_text(&spent),
                    spend: spend_text(&spent),
                    hit: hit_text(spent.tokens),
                    detail: job.request.clone().unwrap_or_else(dash),
                    skill_count: self.lead_skills(id).map(<[String]>::len),
                })
            }
            Node::Lead(id) => {
                let lead = self.lead(id)?;
                Some(RowText {
                    kind: Kind::Lead,
                    name: lead.vendor.clone(),
                    pattern: None,
                    word: None,
                    state: "session".into(),
                    is_live: false,
                    model: lead
                        .model
                        .as_deref()
                        .map_or_else(dash, |model| short_model(model).to_owned()),
                    time: dash(),
                    tokens: dash(),
                    spend: dash(),
                    hit: dash(),
                    detail: format!("Job {id} · interactive session"),
                    skill_count: Some(lead.skills.len()),
                })
            }
            Node::Run(id) => {
                let run = self.run(*id)?;
                let spent = WatchData::own_spent(run);
                let name = super::readable::task(run)
                    .or(run.label.as_deref())
                    .unwrap_or(&run.purpose)
                    .to_owned();
                Some(RowText {
                    kind: self.kind(node),
                    word: step_word(run),
                    name: match self.marks(run) {
                        marks if marks.is_empty() => name,
                        marks => format!("{marks} {name}"),
                    },
                    pattern: self
                        .packet_of_run(*id)
                        .and_then(|packet| packet.decided.as_ref())
                        .map(|decided| decided.tag.clone()),
                    state: run.status.clone(),
                    is_live: self.is_live(node),
                    model: short_model(model_of(run)).to_owned(),
                    time: duration_text(run.elapsed_ms),
                    tokens: total_text(&spent),
                    spend: spend_text(&spent),
                    hit: hit_text(spent.tokens),
                    detail: run_detail(run),
                    skill_count: Some(run.skills.len()),
                })
            }
        }
    }
}

/// The mark in front of a run that resumes another, and of one that took a
/// step-up; a role shows as `[critic]`.
pub(in crate::commands::watch) const RESUMES: &str = "↻";
pub(in crate::commands::watch) const STEPPED_UP: &str = "⇧";

impl WatchData {
    /// `↻ ⇧ [critic]`: the marks of a run's row, each only where it applies.
    fn marks(&self, run: &RunRecord) -> String {
        let took = self
            .jobs
            .iter()
            .flat_map(|job| &job.packets)
            .flat_map(|packet| &packet.step_ups)
            .any(|step_up| step_up.taken_by == Some(run.run));
        let mut marks = Vec::new();
        if run.resumed_from.is_some() {
            marks.push(RESUMES.to_owned());
        }
        if took {
            marks.push(STEPPED_UP.to_owned());
        }
        if let Some(role) = &run.role {
            marks.push(format!("[{role}]"));
        }
        marks.join(" ")
    }
}

/// The kind word, then the name: `job 3`, `worker auth module`.
pub(in crate::commands::watch) fn labelled(kind: Kind, name: &str) -> String {
    format!("{} {name}", kind.name())
}

/// `home › job 3 › orchestrator billing › worker tests`.
pub(in crate::commands::watch) fn breadcrumb(data: &WatchData, nav: &Nav) -> Vec<String> {
    let mut crumbs = vec!["home".to_owned()];
    for node in &nav.at {
        let name = data.row_text(node).map_or_else(dash, |row| row.name);
        crumbs.push(labelled(data.kind(node), &name));
    }
    crumbs
}

/// The crumbs that fit in `width` columns joined by ` › `. The crumbs nearest
/// home give way first, to one `…`, so the node in view always shows.
pub(in crate::commands::watch) fn fit_crumbs(crumbs: &[String], width: usize) -> Vec<String> {
    let Some(last) = crumbs.last() else {
        return Vec::new();
    };
    let mut used = text_width(last);
    let mut start = crumbs.len() - 1;
    // A shortened trail needs four extra columns for “…” and the divider.
    for (i, crumb) in crumbs[..start].iter().enumerate().rev() {
        let next = used + 3 + text_width(crumb);
        if next > width {
            break;
        }
        used = next;
        start = i;
    }
    if start == 0 && used <= width {
        return crumbs.to_vec();
    }
    while start < crumbs.len() && used + 4 > width {
        used = used.saturating_sub(text_width(&crumbs[start]) + 3);
        start += 1;
    }
    if start == crumbs.len() {
        return vec![ellipsis(last, width)];
    }
    let mut parts = vec!["…".to_owned()];
    parts.extend_from_slice(&crumbs[start..]);
    parts
}

/// The guide in front of each row, such as `│  └─ `, from the depth of every
/// row in the order they are shown. A row at depth 0 has none.
pub(in crate::commands::watch) fn tree_guide(depths: &[usize], row: usize) -> String {
    let depth = depths[row];
    (1..=depth)
        .map(
            |level| match (level == depth, has_later_sibling(depths, row, level)) {
                (true, true) => "├─ ",
                (true, false) => "└─ ",
                (false, true) => "│  ",
                (false, false) => "   ",
            },
        )
        .collect()
}

/// Whether a row at `level` comes after `row` before the tree climbs above `level`.
fn has_later_sibling(depths: &[usize], row: usize, level: usize) -> bool {
    depths[row + 1..]
        .iter()
        .take_while(|depth| **depth >= level)
        .any(|depth| *depth == level)
}

/// How many terminal columns `text` takes: a wide character takes two.
pub(in crate::commands::watch) fn text_width(text: &str) -> usize {
    Span::raw(text).width()
}

/// `text` cut to `width` terminal columns, with `…` as its last when it was
/// wider. A wide character is kept whole or left out, never cut in half.
pub(in crate::commands::watch) fn ellipsis(text: &str, width: usize) -> String {
    if text_width(text) <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut kept = String::new();
    let mut used = 0;
    for cluster in Span::raw(text).styled_graphemes(Style::new()) {
        used += text_width(cluster.symbol);
        if used >= width {
            break;
        }
        kept.push_str(cluster.symbol);
    }
    // `Billing…`, not `Billing …`.
    kept.truncate(kept.trim_end().len());
    kept.push('…');
    kept
}
