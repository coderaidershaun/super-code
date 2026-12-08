//! Provides the texts of `super-code watch`: rows, crumbs, rail and tree guides, to
//! support the screen and its tests so that a figure is written one way everywhere.

use ratatui::text::Span;

use super::data::{Tokens, WatchData, is_tally, tokens_of};
use super::nav::{Kind, Nav, Node};
use crate::store::RunRecord;

/// What the home screen says when the store holds no run of the project.
pub const NO_RUN: &str = "This store holds no run. Runs are recorded for the project: the nearest \
     folder above where super-code was started that holds .super-code, else the top of its git tree.";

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
    /// Each skill the run was given, and whether it opened a file of it.
    pub skills: Vec<(String, bool)>,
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

pub fn dash() -> String {
    "-".to_owned()
}

/// `950`, `61.0k`, `1.2M`. Counts are cut, not rounded, so `999999` never
/// shows as `1000.0k`.
pub fn short_count(count: u64) -> String {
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
pub fn hit_text(tokens: Option<Tokens>) -> String {
    match tokens {
        None => dash(),
        Some(tokens) => tokens
            .hit_percent()
            .map_or_else(|| "–".to_owned(), |percent| format!("{percent}%")),
    }
}

/// `$0.004`, `$0.420`, `$12.34`, `$123`, `<$0.001`, or `$0`. Cut, not rounded.
pub fn cost_text(usd: f64) -> String {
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
pub fn total_text(spent: &Spent) -> String {
    match spent.tokens {
        None => dash(),
        Some(tokens) if spent.has_tally => format!("≈{}", short_count(tokens.total())),
        Some(tokens) => short_count(tokens.total()),
    }
}

/// `$0.420`, `≥$0.420` when a run below has no cost yet, `-` with none.
pub fn spend_text(spent: &Spent) -> String {
    match spent.cost_usd {
        None => dash(),
        Some(cost) if spent.uncosted > 0 => format!("≥{}", cost_text(cost)),
        Some(cost) => cost_text(cost),
    }
}

/// `41s`, `2m05s`, `1h02m`.
pub fn duration_text(milliseconds: i64) -> String {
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
pub fn started_text(started_at: &str) -> String {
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

pub fn short_model(model: &str) -> String {
    model.strip_prefix("claude-").unwrap_or(model).to_owned()
}

/// The model the vendor reported, else the one the run was started with.
pub fn model_of(run: &RunRecord) -> &str {
    run.model_reported.as_deref().unwrap_or(&run.model)
}

/// `1 job`, `2 jobs`.
pub fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The mark in front of a skill the run opened, for a screen without colour
/// and for `watch --once`.
pub const OPENED: &str = "✓";

/// Each given skill, and whether a tool call of the run named a file of it.
pub fn skills_of(run: &RunRecord) -> Vec<(String, bool)> {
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
pub fn step_word(run: &RunRecord) -> Option<&'static str> {
    use crate::commands::decision::step;
    match run.step.as_deref()? {
        step::FIT_REQUEST => Some("fit request"),
        step::FIT_JOB => Some("fit job"),
        step::FIT_PROMPT => Some("fit prompt"),
        step::COUNT_ORCHESTRATORS => Some("sizing"),
        step::CHOOSE_PATTERN => Some("choosing"),
        step::ASK => Some("question"),
        _ => None,
    }
}

/// What a decision is for and what its answer was used for, in a sentence.
pub fn step_sentence(run: &RunRecord) -> Option<String> {
    use crate::commands::decision::step;
    let rewrite = run.purpose == "prompt-improve";
    let fit = |what: &str, used: &str| match rewrite {
        true => format!("Rewrites {what} for the model that receives it; {used} gets the rewrite."),
        false => format!(
            "Checks whether {what} needs rewriting for the model that receives it; on yes, a \
             rewrite follows, else {used} gets it unchanged."
        ),
    };
    let sentence = match run.step.as_deref()? {
        step::FIT_REQUEST => format!("Fitting the request, at /super-code. {}", fit("your request", "the lead")),
        step::FIT_JOB => format!(
            "Fitting an orchestrator's job, at packets ready. {}",
            fit("its job.md", "the orchestrator, as fitted.md,")
        ),
        step::FIT_PROMPT => format!("Fitting a prompt given to super-code. {}", fit("the prompt", "its agent")),
        step::COUNT_ORCHESTRATORS => "Sizing the work, after the brief: reads the brief and names one orchestrator per feature; packets new makes a packet for each.".to_owned(),
        step::CHOOSE_PATTERN => "Choosing the pattern, at packets ready: answers yes/no questions about one orchestrator's job; the table turns them into its pattern and models, shown on the screen.".to_owned(),
        step::ASK => "An agent's own question, through super-code decision; super-code only held the answer to its schema.".to_owned(),
        _ => return None,
    };
    Some(sentence)
}

/// `run 12  code-writing`.
fn run_detail(run: &RunRecord) -> String {
    format!("run {}  {}", run.run, run.purpose)
}

impl WatchData {
    /// What `node` and every run below it spent.
    pub fn spent(&self, node: &Node) -> Spent {
        let mut spent = Spent::default();
        let own = match node {
            Node::Run(id) => self.run(*id),
            Node::Job(_) => None,
        };
        let below = self.below(node);
        let runs = below.iter().filter_map(|(node, _)| match node {
            Node::Run(id) => self.run(*id),
            Node::Job(_) => None,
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
            Node::Job(_) => false,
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
                    state: job.status.clone().unwrap_or_else(dash),
                    is_live: self.is_live(node),
                    model: dash(),
                    time: first.map_or_else(dash, |run| short_started(&run.started_at)),
                    tokens: total_text(&spent),
                    spend: spend_text(&spent),
                    hit: hit_text(spent.tokens),
                    detail: job.request.clone().unwrap_or_else(dash),
                    skills: Vec::new(),
                })
            }
            Node::Run(id) => {
                let run = self.run(*id)?;
                let spent = WatchData::own_spent(run);
                Some(RowText {
                    kind: self.kind(node),
                    word: step_word(run),
                    name: run.label.clone().unwrap_or_else(|| run.purpose.clone()),
                    pattern: self
                        .packet_of_run(*id)
                        .and_then(|packet| packet.decided.as_ref())
                        .map(|decided| decided.tag.clone()),
                    state: run.status.clone(),
                    is_live: self.is_live(node),
                    model: short_model(model_of(run)),
                    time: duration_text(run.elapsed_ms),
                    tokens: total_text(&spent),
                    spend: spend_text(&spent),
                    hit: hit_text(spent.tokens),
                    detail: run_detail(run),
                    skills: skills_of(run),
                })
            }
        }
    }
}

/// The kind word, then the name: `job 3`, `worker auth module`.
pub fn labelled(kind: Kind, name: &str) -> String {
    format!("{} {name}", kind.name())
}

/// `home › job 3 › orchestrator billing › worker tests`.
pub fn breadcrumb(data: &WatchData, nav: &Nav) -> Vec<String> {
    let mut crumbs = vec!["home".to_owned()];
    for node in &nav.at {
        let name = data.row_text(node).map_or_else(dash, |row| row.name);
        crumbs.push(labelled(data.kind(node), &name));
    }
    crumbs
}

/// The crumbs that fit in `width` columns joined by ` › `. The crumbs nearest
/// home give way first, to one `…`, so the node in view always shows.
pub fn fit_crumbs(crumbs: &[String], width: usize) -> Vec<String> {
    let joined_width = |parts: &[String]| {
        parts.iter().map(|part| text_width(part)).sum::<usize>() + 3 * parts.len().saturating_sub(1)
    };
    if joined_width(crumbs) <= width {
        return crumbs.to_vec();
    }
    for first_kept in 1..crumbs.len() {
        let mut parts = vec!["…".to_owned()];
        parts.extend_from_slice(&crumbs[first_kept..]);
        if joined_width(&parts) <= width {
            return parts;
        }
    }
    let last = crumbs
        .last()
        .map_or_else(String::new, |crumb| ellipsis(crumb, width));
    vec![last]
}

/// The kinds from the top of the tree to the node in view, that one in
/// brackets: `job › orchestrator › [worker]`. Empty on the home screen.
pub fn rail_text(data: &WatchData, nav: &Nav) -> String {
    let Some(at) = nav.current() else {
        return String::new();
    };
    data.trail(at)
        .iter()
        .map(|node| {
            let name = data.kind(node).name();
            if node == at {
                format!("[{name}]")
            } else {
                name.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" › ")
}

/// The guide in front of each row, such as `│  └─ `, from the depth of every
/// row in the order they are shown. A row at depth 0 has none.
pub fn tree_guides(depths: &[usize]) -> Vec<String> {
    (0..depths.len())
        .map(|row| {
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
        })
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
pub fn text_width(text: &str) -> usize {
    Span::raw(text).width()
}

/// `text` cut to `width` terminal columns, with `…` as its last when it was
/// wider. A wide character is kept whole or left out, never cut in half.
pub fn ellipsis(text: &str, width: usize) -> String {
    if text_width(text) <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut kept = String::new();
    let mut used = 0;
    let mut buffer = [0; 4];
    for character in text.chars() {
        let character_width = text_width(character.encode_utf8(&mut buffer));
        if used + character_width > width - 1 {
            break;
        }
        kept.push(character);
        used += character_width;
    }
    // `Billing…`, not `Billing …`.
    kept.truncate(kept.trim_end().len());
    kept.push('…');
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipsis_counts_terminal_columns_and_keeps_wide_characters_whole() {
        assert_eq!(ellipsis("hello", 5), "hello");
        assert_eq!(ellipsis("hello world", 6), "hello…");
        assert_eq!(ellipsis("構築する仕事", 8), "構築す…");
        assert_eq!(ellipsis("構築する仕事", 6), "構築…");
        assert_eq!(ellipsis("abc", 0), "");
        assert_eq!(ellipsis("abc", 1), "…");
    }

    #[test]
    fn counts_and_costs_are_cut_not_rounded() {
        assert_eq!(short_count(950), "950");
        assert_eq!(short_count(61_049), "61.0k");
        assert_eq!(short_count(999_999), "999.9k");
        assert_eq!(short_count(1_250_000), "1.2M");
        assert_eq!(cost_text(0.0), "$0");
        assert_eq!(cost_text(0.000_4), "<$0.001");
        assert_eq!(cost_text(0.042_9), "$0.042");
        assert_eq!(cost_text(12.349), "$12.34");
        assert_eq!(duration_text(125_000), "2m05s");
    }

    #[test]
    fn fit_crumbs_gives_up_the_crumbs_nearest_home_first() {
        let crumbs: Vec<String> = ["home", "job 3", "orchestrator billing", "worker tests"]
            .map(str::to_owned)
            .into();
        assert_eq!(fit_crumbs(&crumbs, 80), crumbs);
        assert_eq!(
            fit_crumbs(&crumbs, 40),
            ["…", "orchestrator billing", "worker tests"]
        );
        assert_eq!(fit_crumbs(&crumbs, 10), ["worker te…"]);
    }
}
