//! Provides totals for watch, to support a bounded run tree so that older
//! runs still contribute to each assignment and its master.

use super::data::{Tokens, WatchData, from_counts, is_tally, tokens_of};
use super::nav::Node;
use crate::store::{RunRecord, watch::JobUsage};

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
    fn include(&mut self, other: Self) {
        if let Some(tokens) = other.tokens {
            self.tokens = Some(self.tokens.unwrap_or_default().plus(tokens));
        }
        if let Some(cost) = other.cost_usd {
            *self.cost_usd.get_or_insert(0.0) += cost;
        }
        self.has_tally |= other.has_tally;
        self.uncounted += other.uncounted;
        self.uncosted += other.uncosted;
    }
}

impl From<&JobUsage> for Spent {
    fn from(job: &JobUsage) -> Self {
        Self {
            tokens: from_counts(job.counts),
            has_tally: job.has_tally,
            uncounted: job.uncounted,
            cost_usd: job.cost_usd,
            uncosted: job.uncosted,
        }
    }
}

impl WatchData {
    /// What `node` and every run below it spent. A job aggregate replaces
    /// the whole visible subtree, including older live runs and their parents.
    pub fn spent(&self, node: &Node) -> Spent {
        if let Node::Job(id) = node
            && let Some(job) = self.usage.get(id)
        {
            return job.into();
        }
        let mut spent = Spent::default();
        if matches!(node, Node::Master(_)) {
            for job in self.children(Some(node)) {
                spent.include(self.spent(&job));
            }
            return spent;
        }
        let below = self.below(node);
        for node in std::iter::once(node).chain(below.iter().map(|(child, _)| child)) {
            if let Node::Run(id) = node
                && let Some(run) = self.run(*id)
            {
                spent.include(Self::own_spent(run));
            }
        }
        spent
    }

    /// What the run itself spent, without the runs below it.
    pub fn own_spent(run: &RunRecord) -> Spent {
        let tokens = tokens_of(run);
        Spent {
            tokens,
            has_tally: tokens.is_some() && is_tally(run),
            uncounted: usize::from(tokens.is_none() && run.status == "running"),
            cost_usd: run.cost_usd,
            uncosted: usize::from(run.cost_usd.is_none()),
        }
    }
}
