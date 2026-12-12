//! Provides the place in `super-code watch` and the tree of jobs and runs, to support
//! moving through the agents with keys so that a test of it needs no terminal.

use std::collections::HashMap;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::data::WatchData;
use crate::store::RunRecord;

/// The interactive lead belongs to the job but has no CLI run of its own.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    Job(String),
    Lead(String),
    Run(i64),
}

/// What a node is, named the same way in every view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Job,
    Lead,
    Orchestrator,
    /// A system-1 or prompt-improve run that answers one question.
    Decision,
    /// The clean-up orchestrator of a job.
    CleanUp,
    /// A run that no orchestrator started.
    Agent,
    /// A run an orchestrator started.
    Worker,
    /// A run any other run started.
    Helper,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Job => "job",
            Kind::Lead => "lead",
            Kind::Orchestrator => "orchestrator",
            Kind::Decision => "decision",
            Kind::CleanUp => "clean-up",
            Kind::Agent => "agent",
            Kind::Worker => "worker",
            Kind::Helper => "helper",
        }
    }
}

/// One row of a screen, `indent` levels below the first rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenRow {
    pub node: Node,
    pub indent: usize,
}

impl WatchData {
    /// The job or run a run hangs under: the run that started it when the
    /// view holds that run, else its job, else nothing (the home screen).
    pub fn parent_of_run(&self, run: &RunRecord) -> Option<Node> {
        match run.parent {
            Some(parent) if parent != run.run && self.run(parent).is_some() => {
                Some(Node::Run(parent))
            }
            _ => run.job.clone().map(Node::Job),
        }
    }

    pub fn parent(&self, node: &Node) -> Option<Node> {
        match node {
            Node::Job(_) => None,
            Node::Lead(id) => Some(Node::Job(id.clone())),
            Node::Run(id) => self.run(*id).and_then(|run| self.parent_of_run(run)),
        }
    }

    pub fn contains(&self, node: &Node) -> bool {
        match node {
            Node::Job(id) => self.job(id).is_some(),
            Node::Lead(id) => self.lead(id).is_some(),
            Node::Run(id) => self.run(*id).is_some(),
        }
    }

    /// The nodes right below `at`, the home screen when `None`.
    pub fn children(&self, at: Option<&Node>) -> Vec<Node> {
        self.kids.get(&at.cloned()).cloned().unwrap_or_default()
    }

    /// The nodes right below every node: on the home screen newest first, a
    /// job by its first run and one with no run yet as the newest; below a
    /// node in the order they started.
    pub(super) fn children_of_every_node(&self) -> HashMap<Option<Node>, Vec<Node>> {
        let mut kids: HashMap<Option<Node>, Vec<(i64, Node)>> = HashMap::new();
        let mut first_run: HashMap<&str, i64> = HashMap::new();
        for run in &self.runs {
            if let Some(job) = &run.job {
                let first = first_run.entry(job).or_insert(run.run);
                *first = (*first).min(run.run);
            }
            kids.entry(self.parent_of_run(run))
                .or_default()
                .push((run.run, Node::Run(run.run)));
        }
        let home = kids.entry(None).or_default();
        for job in self.jobs.iter().rev() {
            let first = first_run.get(job.id.as_str()).copied().unwrap_or(i64::MAX);
            home.push((first, Node::Job(job.id.clone())));
        }
        kids.into_iter()
            .map(|(parent, mut items)| {
                match parent {
                    None => items.sort_by_key(|(id, _)| std::cmp::Reverse(*id)),
                    Some(_) => items.sort_by_key(|(id, _)| *id),
                }
                (parent, items.into_iter().map(|(_, node)| node).collect())
            })
            .collect()
    }

    /// Every node below `at`, in tree order, with its depth below `at` from 1.
    pub fn below(&self, at: &Node) -> Vec<(Node, usize)> {
        let mut rows = Vec::new();
        self.push_below(at, 1, &mut rows);
        rows
    }

    fn push_below(&self, at: &Node, depth: usize, rows: &mut Vec<(Node, usize)>) {
        for child in self.children(Some(at)) {
            // Runs that name each other as parent would never end.
            if rows.iter().any(|(seen, _)| *seen == child) || child == *at {
                continue;
            }
            rows.push((child.clone(), depth));
            self.push_below(&child, depth + 1, rows);
        }
    }

    /// The rows of the screen of `at`, the home screen when `None`: the home
    /// screen lists jobs and runs that hang under nothing, a job or a run
    /// lists every run below it as a tree.
    pub fn rows(&self, at: Option<&Node>) -> Vec<ScreenRow> {
        match at {
            None => self
                .children(None)
                .into_iter()
                .map(|node| ScreenRow { node, indent: 0 })
                .collect(),
            Some(node) => {
                let mut rows = Vec::new();
                // The session that receives the request is inspectable without
                // inventing a run id, cost or event stream for it.
                if let Node::Job(id) = node
                    && self.lead(id).is_some()
                {
                    rows.push(ScreenRow {
                        node: Node::Lead(id.clone()),
                        indent: 0,
                    });
                }
                rows.extend(self.below(node).into_iter().map(|(node, depth)| ScreenRow {
                    node,
                    indent: depth - 1,
                }));
                rows
            }
        }
    }

    /// The path from home to `node`, `node` last.
    pub fn trail(&self, node: &Node) -> Vec<Node> {
        let mut trail = vec![node.clone()];
        while let Some(parent) = self.parent(trail.last().unwrap_or(node)) {
            if trail.contains(&parent) {
                break;
            }
            trail.push(parent);
        }
        trail.reverse();
        trail
    }

    pub fn kind(&self, node: &Node) -> Kind {
        let id = match node {
            Node::Job(_) => return Kind::Job,
            Node::Lead(_) => return Kind::Lead,
            Node::Run(id) => id,
        };
        let Some(run) = self.run(*id) else {
            return Kind::Helper;
        };
        match run.purpose.as_str() {
            "code-orchestration" => return Kind::Orchestrator,
            "system-1" | "prompt-improve" | "git-commit" => return Kind::Decision,
            "code-clean-orchestration" => return Kind::CleanUp,
            _ => {}
        }
        match self.parent_of_run(run) {
            Some(parent @ Node::Run(_))
                if [Kind::Orchestrator, Kind::CleanUp].contains(&self.kind(&parent)) =>
            {
                Kind::Worker
            }
            Some(Node::Run(_)) => Kind::Helper,
            _ => Kind::Agent,
        }
    }

    /// How many levels below its top node the deepest node of the tree that
    /// holds `at` is, counting the top as level 1.
    pub fn tree_depth(&self, at: &Node) -> usize {
        let trail = self.trail(at);
        let top = trail.first().unwrap_or(at);
        let depth = 1 + self
            .below(top)
            .iter()
            .map(|(_, depth)| *depth)
            .max()
            .unwrap_or(0);
        if let Node::Job(id) = top
            && self.lead(id).is_some()
        {
            depth.max(2)
        } else {
            depth
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    In,
    Out,
    Home,
    ScrollUp,
    ScrollDown,
    PageUp,
    PageDown,
    PreviousStage,
    NextStage,
    Help,
    Quit,
    Other,
}

impl Key {
    /// Only a key press counts, so a terminal that also reports releases does not move twice.
    pub fn of(event: &KeyEvent) -> Key {
        if event.kind != KeyEventKind::Press {
            return Key::Other;
        }
        // `Ctrl-C` reaches the program as a key in raw mode, not as a signal.
        if event.modifiers.contains(KeyModifiers::CONTROL) && event.code == KeyCode::Char('c') {
            return Key::Quit;
        }
        match event.code {
            KeyCode::Up | KeyCode::Char('k') => Key::Up,
            KeyCode::Down | KeyCode::Char('j') => Key::Down,
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => Key::In,
            KeyCode::Esc | KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h') => Key::Out,
            KeyCode::Home | KeyCode::Char('g') => Key::Home,
            KeyCode::Char('[') => Key::ScrollUp,
            KeyCode::Char(']') => Key::ScrollDown,
            KeyCode::PageUp => Key::PageUp,
            KeyCode::PageDown => Key::PageDown,
            KeyCode::Char('p') => Key::PreviousStage,
            KeyCode::Char('n') => Key::NextStage,
            KeyCode::Char('?') => Key::Help,
            KeyCode::Char('q') => Key::Quit,
            _ => Key::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Continue,
    Quit,
}

/// The visible rows of the summary. Bound the offset after every draw because
/// both a terminal resize and a live update can change how many lines fit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scroll {
    pub offset: usize,
    pub room: usize,
    pub total: usize,
}

impl Scroll {
    pub fn resized(self, total: usize, room: usize) -> Self {
        Self {
            offset: self.offset.min(total.saturating_sub(room)),
            room,
            total,
        }
    }

    fn move_by(&mut self, key: Key) {
        let page = self.room.saturating_sub(1).max(1);
        self.offset = match key {
            Key::Up | Key::ScrollUp => self.offset.saturating_sub(1),
            Key::Down | Key::ScrollDown => self.offset.saturating_add(1),
            Key::PageUp => self.offset.saturating_sub(page),
            Key::PageDown => self.offset.saturating_add(page),
            _ => self.offset,
        }
        .min(self.total.saturating_sub(self.room));
    }
}

/// The node in view and the selected row, each as its path from home, so both
/// survive a refresh that drops them: they fall back to their nearest parent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Nav {
    /// Empty on the home screen.
    pub at: Vec<Node>,
    /// The path to the selected row; equal to `at` when the screen has no row.
    pub selected: Vec<Node>,
    pub is_help_shown: bool,
    pub scroll: Scroll,
}

impl Nav {
    pub fn current(&self) -> Option<&Node> {
        self.at.last()
    }

    /// The selected row, `None` when the screen has none.
    pub fn selected_node(&self) -> Option<&Node> {
        (self.selected.len() > self.at.len())
            .then(|| self.selected.last())
            .flatten()
    }

    /// Home previews the selected job, never a run's skill list.
    pub fn summary_node(&self) -> Option<&Node> {
        self.current().or_else(|| {
            self.selected_node()
                .filter(|node| matches!(node, Node::Job(_)))
        })
    }

    fn keep_position(mut self, old: &Nav) -> Self {
        if self.summary_node() == old.summary_node() {
            self.scroll = old.scroll;
        } else {
            self.scroll = Scroll::default();
        }
        self
    }

    /// The same place in new data: a node that is gone gives way to its nearest parent.
    pub fn refreshed(&self, data: &WatchData) -> Nav {
        let at = self
            .at
            .iter()
            .rev()
            .find(|node| data.contains(node))
            .map_or_else(Vec::new, |node| data.trail(node));
        let selected = self
            .selected
            .iter()
            .rev()
            .find(|node| data.contains(node))
            .map(|node| data.trail(node))
            .filter(|trail| trail.len() > at.len() && trail.starts_with(&at));
        let selected = selected.unwrap_or_else(|| first_row(data, &at));
        Nav {
            at,
            selected,
            is_help_shown: self.is_help_shown,
            ..Nav::default()
        }
        .keep_position(self)
    }
}

/// The path to the first row of the screen of `at`, or `at` when it has none.
fn first_row(data: &WatchData, at: &[Node]) -> Vec<Node> {
    data.rows(at.last())
        .first()
        .map_or_else(|| at.to_vec(), |row| data.trail(&row.node))
}

/// The place after one key. The selection stops at the first and last row.
pub fn on_key(nav: &Nav, key: Key, data: &WatchData) -> (Nav, Action) {
    let mut nav = nav.refreshed(data);
    if key == Key::Quit {
        return (nav, Action::Quit);
    }
    if nav.is_help_shown {
        let closed = Nav {
            is_help_shown: false,
            ..nav
        };
        return (closed, Action::Continue);
    }
    let rows = data.rows(nav.current());
    if matches!(
        key,
        Key::ScrollUp | Key::ScrollDown | Key::PageUp | Key::PageDown
    ) || rows.is_empty() && matches!(key, Key::Up | Key::Down)
    {
        nav.scroll.move_by(key);
        return (nav, Action::Continue);
    }
    let index = nav
        .selected_node()
        .and_then(|node| rows.iter().position(|row| &row.node == node));
    let select = |index: usize| -> Nav {
        Nav {
            selected: rows
                .get(index)
                .map_or_else(|| nav.at.clone(), |row| data.trail(&row.node)),
            ..nav.clone()
        }
        .keep_position(&nav)
    };
    let next = match key {
        Key::Up => select(index.unwrap_or(0).saturating_sub(1)),
        Key::Down => select(index.map_or(0, |index| (index + 1).min(rows.len().saturating_sub(1)))),
        Key::In => match nav.selected_node() {
            Some(_) => {
                let at = nav.selected.clone();
                Nav {
                    selected: first_row(data, &at),
                    at,
                    ..Nav::default()
                }
            }
            None => nav,
        },
        Key::Out => {
            let mut at = nav.at.clone();
            if at.pop().is_some() {
                Nav {
                    selected: nav.at.clone(),
                    at,
                    ..Nav::default()
                }
            } else {
                nav
            }
        }
        Key::Home => match nav.at.first() {
            Some(top) => Nav {
                at: Vec::new(),
                selected: vec![top.clone()],
                ..Nav::default()
            },
            None => nav,
        },
        Key::Help => Nav {
            is_help_shown: true,
            ..nav
        },
        _ => nav,
    };
    (next, Action::Continue)
}

#[cfg(test)]
#[path = "nav_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "draw_tests.rs"]
mod draw_tests;
