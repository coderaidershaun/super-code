//! Provides the controls of the live monitor, to support exploring long lists
//! so that opening a match and coming back keeps the reader's place.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::data::WatchData;
use super::demo;
pub(super) use super::tree::Kind;
pub use super::tree::Node;
use super::tree::ScreenRow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Key {
    Up,
    Down,
    In,
    Out,
    Home,
    First,
    Last,
    ScrollUp,
    ScrollDown,
    PageUp,
    PageDown,
    PreviousStage,
    NextStage,
    Help,
    Quit,
    Find,
    Type(char),
    Erase,
    Live,
    Expand,
    Preview,
    Other,
}

impl Key {
    fn of(event: KeyEvent, editing: bool) -> Key {
        if event.kind == KeyEventKind::Release {
            return Key::Other;
        }
        if event.modifiers.contains(KeyModifiers::CONTROL) {
            return match event.code {
                KeyCode::Char('c') => Key::Quit,
                _ => Key::Other,
            };
        }
        match event.code {
            KeyCode::Char(c) if editing && !c.is_control() => Key::Type(c),
            KeyCode::Backspace if editing => Key::Erase,
            KeyCode::Up | KeyCode::Char('k') => Key::Up,
            KeyCode::Down | KeyCode::Char('j') => Key::Down,
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => Key::In,
            KeyCode::Esc | KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h') => Key::Out,
            KeyCode::Home | KeyCode::Char('g') => Key::Home,
            KeyCode::Char('^') => Key::First,
            KeyCode::End | KeyCode::Char('G') => Key::Last,
            KeyCode::Char('[') => Key::ScrollUp,
            KeyCode::Char(']') => Key::ScrollDown,
            KeyCode::PageUp => Key::PageUp,
            KeyCode::PageDown => Key::PageDown,
            KeyCode::Char('p') => Key::PreviousStage,
            KeyCode::Char('n') => Key::NextStage,
            KeyCode::Char('?') => Key::Help,
            KeyCode::Char('q') => Key::Quit,
            KeyCode::Char('/') => Key::Find,
            KeyCode::Char('a') => Key::Live,
            KeyCode::Char(' ') => Key::Preview,
            KeyCode::Tab | KeyCode::BackTab => Key::Expand,
            _ => Key::Other,
        }
    }
}

/// The visible rows of the summary. Bound the offset after every draw because
/// both a terminal resize and a live update can change how many lines fit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Scroll {
    pub offset: usize,
    pub room: usize,
    pub total: usize,
}

impl Scroll {
    pub(super) fn resized(self, total: usize, room: usize) -> Self {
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
            Key::First => 0,
            Key::Last => usize::MAX,
            _ => self.offset,
        }
        .min(self.total.saturating_sub(self.room));
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Filter {
    pub query: String,
    pub live: bool,
}

impl Filter {
    pub(super) fn active(&self) -> bool {
        self.live || !self.query.is_empty()
    }

    fn matches(&self, node: &Node, data: &WatchData, query: &str) -> bool {
        if self.live && !data.has_open_work(node) {
            return false;
        }
        if query.is_empty() {
            return true;
        }
        if let Some(id) = query
            .strip_prefix('#')
            .and_then(|id| id.parse::<i64>().ok())
        {
            return *node == Node::Run(data.activity.recovery.agent(id));
        }
        let contains = |s: &str| s.to_lowercase().contains(query);
        let Some(row) = data.row_text(node) else {
            return false;
        };
        if [
            row.kind.name(),
            &row.name,
            &row.state,
            super::view::state_label(&row.state),
            &row.model,
            &row.detail,
        ]
        .into_iter()
        .any(contains)
            || row.word.is_some_and(contains)
            || row.pattern.as_deref().is_some_and(contains)
        {
            return true;
        }
        match node {
            Node::Master(_) => data.children(Some(node)).iter().any(|child| {
                let Node::Job(job) = child else { return false };
                data.activity
                    .members
                    .get(job)
                    .is_some_and(|member| contains(&member.label))
            }),
            Node::Run(id) => data.current(*id).is_some_and(|run| {
                contains(&format!("#{id}"))
                    || contains(&run.vendor)
                    || contains(&run.purpose)
                    || run.label.as_deref().is_some_and(contains)
                    || run.skills.iter().any(|s| contains(s))
            }),
            Node::Job(id) | Node::Lead(id) => data.lead(id).is_some_and(|lead| {
                contains(&lead.vendor) || lead.skills.iter().any(|s| contains(s))
            }),
        }
    }
}

/// A return point is the screen we actually came from. A job's flat list
/// can open a grandchild directly, skipping several intermediate parents.
#[derive(Debug, Default)]
struct ReturnPoint {
    at: Vec<Node>,
    filter: Filter,
    preview: bool,
    scroll: Scroll,
}

#[derive(Debug, Default)]
pub(super) struct Nav {
    pub at: Vec<Node>,
    pub rows: Vec<ScreenRow>,
    selected: Vec<Node>,
    pub filter: Filter,
    search_origin: Option<Vec<Node>>,
    pub expanded: bool,
    pub preview: bool,
    pub help: Option<Scroll>,
    pub scroll: Scroll,
    history: Vec<ReturnPoint>,
}

impl Nav {
    pub(super) fn new(data: &WatchData) -> Self {
        let mut nav = Self::default();
        nav.refresh(data);
        nav
    }

    pub(super) fn current(&self) -> Option<&Node> {
        self.at.last()
    }

    pub(super) fn editing(&self) -> bool {
        self.search_origin.is_some()
    }

    pub(super) fn selected_node(&self) -> Option<&Node> {
        self.selected.last()
    }

    pub(super) fn summary_node(&self) -> Option<&Node> {
        if self.preview {
            self.selected_node().or_else(|| self.current())
        } else {
            self.current().or_else(|| self.selected_node())
        }
    }

    fn filtered_rows(&self, data: &WatchData) -> Vec<ScreenRow> {
        let mut rows = data.rows(self.current());
        if self.filter.active() {
            let term = self.filter.query.to_lowercase();
            rows.retain(|row| self.filter.matches(&row.node, data, &term));
            // A text match can omit its parent. Live-only includes the
            // full chain, so retain its tree guides.
            if !term.is_empty() {
                for row in &mut rows {
                    row.indent = 0;
                }
            }
        }
        rows
    }

    fn select(&mut self, index: usize, data: &WatchData) {
        let node = self.rows.get(index).map(|row| &row.node);
        if (self.current().is_none() || self.preview) && node != self.selected_node() {
            self.scroll = Scroll::default();
            self.expanded = false;
        }
        self.selected = node.map_or_else(Vec::new, |node| data.trail(node));
    }

    pub(super) fn refresh(&mut self, data: &WatchData) {
        let at = self.at.iter().rev().find(|node| data.contains(node));
        if at != self.current() {
            self.scroll = Scroll::default();
            self.expanded = false;
            self.preview = false;
            self.filter = Filter::default();
            self.search_origin = None;
        }
        self.at = at.map_or_else(Vec::new, |node| data.trail(node));
        self.history
            .retain(|point| point.at.len() < self.at.len() && self.at.starts_with(&point.at));
        self.rows = self.filtered_rows(data);
        let index = self
            .selected
            .iter()
            .rev()
            .find_map(|node| self.rows.iter().position(|row| &row.node == node))
            .unwrap_or(0);
        self.select(index, data);
        if self.selected.is_empty() && !self.filter.active() {
            self.preview = false;
        }
    }

    fn open(&mut self, data: &WatchData) {
        if self.selected.is_empty() {
            return;
        }
        self.history.push(ReturnPoint {
            at: std::mem::take(&mut self.at),
            filter: std::mem::take(&mut self.filter),
            preview: std::mem::take(&mut self.preview),
            scroll: std::mem::take(&mut self.scroll),
        });
        self.at = std::mem::take(&mut self.selected);
        self.refresh(data);
    }

    fn back(&mut self, data: &WatchData) {
        if let Some(point) = self.history.pop() {
            self.selected = std::mem::replace(&mut self.at, point.at);
            self.filter = point.filter;
            self.preview = point.preview;
            self.scroll = point.scroll;
            self.refresh(data);
        }
    }

    /// Returns true only when the user quits, including Ctrl-C while typing.
    pub(super) fn handle(&mut self, event: KeyEvent, data: &mut WatchData) -> bool {
        let key = Key::of(event, self.editing());
        if key == Key::Quit {
            return true;
        }
        if let Some(scroll) = &mut self.help {
            match key {
                Key::Help | Key::Out | Key::In => self.help = None,
                _ => scroll.move_by(key),
            }
            return false;
        }
        if self.editing() && !matches!(key, Key::Up | Key::Down) {
            match key {
                Key::Type(c) => self.filter.query.push(c),
                Key::Erase => {
                    self.filter.query.pop();
                }
                Key::Out => {
                    self.filter.query.clear();
                    self.selected = self.search_origin.take().unwrap_or_default();
                }
                Key::In => self.search_origin = None,
                _ => return false,
            }
            self.refresh(data);
            return false;
        }
        if let Some(done) = data.demo.and_then(|done| demo::next(done, key)) {
            *data = demo::sample(done);
            self.at.truncate(1);
            self.preview = false;
            self.filter = Filter::default();
            self.expanded = false;
            self.scroll = Scroll::default();
            self.refresh(data);
            return false;
        }
        match key {
            Key::Help => self.help = Some(Scroll::default()),
            Key::Home => {
                let selected = self
                    .at
                    .first()
                    .cloned()
                    .or_else(|| self.selected_node().cloned());
                *self = Self {
                    selected: selected.into_iter().collect(),
                    ..Self::default()
                };
                self.refresh(data);
            }
            Key::Expand if self.summary_node().is_some() && self.has_list() => {
                self.expanded = !self.expanded;
                self.scroll = Scroll::default();
            }
            Key::Out if self.expanded => {
                self.expanded = false;
                self.scroll = Scroll::default();
            }
            Key::Out if self.filter.active() => {
                self.filter = Filter::default();
                self.refresh(data);
            }
            Key::Out if self.preview => self.toggle_preview(),
            Key::Out => self.back(data),
            Key::ScrollUp | Key::ScrollDown | Key::PageUp | Key::PageDown => {
                self.scroll.move_by(key)
            }
            _ if self.expanded => self.scroll.move_by(key),
            Key::Preview if self.current().is_some() && self.selected_node().is_some() => {
                self.toggle_preview()
            }
            Key::Find if self.has_list() => self.search_origin = Some(self.selected.clone()),
            Key::Live if self.has_list() => {
                self.filter.live = !self.filter.live;
                self.refresh(data);
            }
            Key::In => self.open(data),
            Key::Up | Key::Down | Key::First | Key::Last => {
                if self.rows.is_empty() {
                    self.scroll.move_by(key);
                    return false;
                }
                let index = self.index();
                let last = self.rows.len() - 1;
                let index = match key {
                    Key::Up => index.saturating_sub(1),
                    Key::Down => (index + 1).min(last),
                    Key::First => 0,
                    _ => last,
                };
                self.select(index, data);
            }
            _ => {}
        }
        false
    }

    fn toggle_preview(&mut self) {
        self.preview = !self.preview;
        self.scroll = Scroll::default();
    }

    pub(super) fn has_list(&self) -> bool {
        self.current().is_none()
            || self.filter.active()
            || self.editing()
            || self.selected_node().is_some()
    }

    pub(super) fn index(&self) -> usize {
        self.rows
            .iter()
            .position(|row| Some(&row.node) == self.selected_node())
            .unwrap_or(0)
    }
}

#[cfg(test)]
#[path = "nav_tests.rs"]
mod tests;
