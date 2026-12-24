//! Provides the job and agent hierarchy, to support navigation and usage totals
//! so that both follow the same parent links even in incomplete records.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::data::WatchData;
use crate::store::RunRecord;

/// The interactive lead belongs to the job but has no CLI run of its own.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    Master(i64),
    Job(String),
    Lead(String),
    Run(i64),
}

/// What a node is, named the same way in every view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Master,
    Job,
    Lead,
    CodeLead,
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
            Kind::Master => "master",
            Kind::Job => "job",
            Kind::Lead => "lead",
            Kind::CodeLead => "code-lead",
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
    pub(super) fn run_state<'a>(&self, run: &'a RunRecord) -> &'a str {
        let job = run.job.as_deref().and_then(|id| self.job(id));
        let packet = job.and_then(|job| {
            job.packets
                .iter()
                .find(|p| run.packet.as_ref() == Some(&p.id) || p.run == Some(run.run))
        });
        self.activity.run_state(
            run,
            job.and_then(|job| job.status.as_deref()),
            packet.map(|p| p.status.as_str()),
        )
    }

    /// Count each resumed agent once and scope its activity to the open branch.
    pub(super) fn agents(&self, at: Option<&Node>) -> Box<dyn Iterator<Item = &RunRecord> + '_> {
        let Some(at) = at else {
            return Box::new(
                self.runs
                    .iter()
                    .filter(|run| self.activity.recovery.current(run.run) == run.run),
            );
        };
        let selected =
            std::iter::once(at.clone()).chain(self.below(at).into_iter().map(|(node, _)| node));
        Box::new(selected.filter_map(|node| match node {
            Node::Run(id) => self.current(id),
            _ => None,
        }))
    }

    pub fn is_live(&self, node: &Node) -> bool {
        match node {
            Node::Run(id) => self
                .current(*id)
                .is_some_and(|run| self.run_state(run) == "running"),
            Node::Lead(_) => false,
            _ => self
                .agents(Some(node))
                .any(|run| self.run_state(run) == "running"),
        }
    }

    /// A held folder can outlast the last recorder. Keep it and the path
    /// to any open agent accessible while filtering.
    pub(super) fn has_open_work(&self, node: &Node) -> bool {
        match node {
            Node::Master(_) => self
                .children(Some(node))
                .iter()
                .any(|child| self.has_open_work(child)),
            Node::Job(id)
                if self.job(id).is_some_and(|job| {
                    matches!(job.status.as_deref(), Some("busy" | "stopping"))
                }) =>
            {
                true
            }
            _ => self.agents(Some(node)).any(|run| run.status == "running"),
        }
    }

    pub(super) fn current(&self, id: i64) -> Option<&RunRecord> {
        self.run(self.activity.recovery.current(id))
    }

    pub(super) fn turns(&self, id: i64) -> impl Iterator<Item = &RunRecord> {
        self.activity
            .recovery
            .turns(id)
            .iter()
            .filter_map(|id| self.run(*id))
    }

    /// The job or run a run hangs under: the run that started it when the
    /// view holds that run, else its job, else nothing (the home screen).
    pub fn parent_of_run(&self, run: &RunRecord) -> Option<Node> {
        let root = self.activity.recovery.agent(run.run);
        let original = self.run(root).unwrap_or(run);
        // A later caller can be a descendant of this agent. Reparenting
        // the original turn to that caller would hide both in a cycle.
        if let Some(parent) = original.parent.and_then(|id| self.run(id)) {
            let id = self.activity.recovery.agent(parent.run);
            if id != root && parent.job == original.job {
                return Some(Node::Run(id));
            }
        }
        original.job.clone().map(Node::Job)
    }

    pub fn parent(&self, node: &Node) -> Option<Node> {
        match node {
            Node::Master(_) => None,
            Node::Job(id) => self
                .activity
                .members
                .get(id)
                .map(|member| Node::Master(member.master)),
            Node::Lead(id) => Some(Node::Job(id.clone())),
            Node::Run(id) => self.run(*id).and_then(|run| self.parent_of_run(run)),
        }
    }

    pub fn contains(&self, node: &Node) -> bool {
        match node {
            Node::Master(_) => self.kids.contains_key(&Some(node.clone())),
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
            if self.activity.recovery.agent(run.run) != run.run {
                continue;
            }
            if let Some(job) = &run.job {
                let first = first_run.entry(job).or_insert(run.run);
                *first = (*first).min(run.run);
            }
            kids.entry(self.parent_of_run(run))
                .or_default()
                .push((run.run, Node::Run(run.run)));
        }
        let mut masters = BTreeMap::new();
        for job in self.jobs.iter().rev() {
            let first = self
                .usage
                .get(&job.id)
                .map(|usage| usage.first)
                .or_else(|| first_run.get(job.id.as_str()).copied())
                .unwrap_or(i64::MAX);
            let node = Node::Job(job.id.clone());
            if let Some(member) = self.activity.members.get(&job.id) {
                let order = job.id.parse().unwrap_or(first);
                kids.entry(Some(Node::Master(member.master)))
                    .or_default()
                    .push((order, node));
                let latest = masters.entry(member.master).or_insert(first);
                *latest = first.max(*latest);
            } else {
                kids.entry(None).or_default().push((first, node));
            }
        }
        for &master in self.activity.empty_masters.keys() {
            kids.entry(Some(Node::Master(master))).or_default();
            masters.insert(master, i64::MAX);
        }
        for (master, order) in masters.into_iter().rev() {
            kids.entry(None)
                .or_default()
                .push((order, Node::Master(master)));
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
        let mut seen = HashSet::from([at]);
        let mut pending = vec![(at, 0)];
        while let Some((node, depth)) = pending.pop() {
            if depth > 0 {
                rows.push((node.clone(), depth));
            }
            if let Some(children) = self.kids.get(&Some(node.clone())) {
                for child in children.iter().rev() {
                    if seen.insert(child) {
                        pending.push((child, depth + 1));
                    }
                }
            }
        }
        rows
    }

    /// The rows of the screen of `at`, the home screen when `None`: the home
    /// screen lists jobs and runs that hang under nothing, a job or a run
    /// lists every run below it as a tree.
    pub fn rows(&self, at: Option<&Node>) -> Vec<ScreenRow> {
        match at {
            None | Some(Node::Master(_)) => self
                .children(at)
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
            Node::Master(_) => return Kind::Master,
            Node::Job(_) => return Kind::Job,
            Node::Lead(_) => return Kind::Lead,
            Node::Run(id) => id,
        };
        let Some(run) = self.run(*id) else {
            return Kind::Helper;
        };
        if run.step.as_deref() == Some(crate::commands::decision::step::REVIEW_VALIDATION) {
            return Kind::Decision;
        }
        if crate::commands::run::is_helper_step(run.step.as_deref()) {
            return Kind::Helper;
        }
        match run.purpose.as_str() {
            "code-lead" if run.step.as_deref() == Some(crate::commands::run::PLAN) => {
                return Kind::CodeLead;
            }
            "code-orchestration" => return Kind::Orchestrator,
            "system-1" | "prompt-improve" | "git-commit" => return Kind::Decision,
            "code-clean-orchestration" => return Kind::CleanUp,
            _ => {}
        }
        // A host may resume a worker directly. The original parent still
        // decides its role, even when inspecting a later run by number.
        let parent = match self.parent_of_run(run) {
            Some(Node::Run(parent)) => self.run(parent),
            _ => None,
        };
        match parent.map(|run| run.purpose.as_str()) {
            Some("code-orchestration" | "code-clean-orchestration") => Kind::Worker,
            Some(_) => Kind::Helper,
            None => Kind::Agent,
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
