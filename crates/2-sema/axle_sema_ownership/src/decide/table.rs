//! One decision per site; a second filing is refused, and the floor is a value.

use std::collections::BTreeMap;

use super::release::Decision;
use crate::close::Closed;

/// The answer to filing a decision.
#[must_use = "a refused filing means two rules decided one site"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filed {
    /// First decision for the site; recorded.
    Accepted,
    /// The site already has a decision; the new one was not recorded.
    Held,
}

/// The decisions of one program, keyed by allocation site.
#[derive(Debug, Clone)]
pub struct DecisionTable<S: Ord, L, T, F> {
    decisions: BTreeMap<S, Decision<L, T, F>>,
}

impl<S: Ord, L, T, F> Default for DecisionTable<S, L, T, F> {
    fn default() -> Self {
        DecisionTable {
            decisions: BTreeMap::new(),
        }
    }
}

impl<S: Ord + Clone, L, T, F> DecisionTable<S, L, T, F> {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// File `decision` for `site`. A second filing leaves the first untouched.
    pub fn file(&mut self, site: S, decision: Decision<L, T, F>) -> Filed {
        match self.decisions.contains_key(&site) {
            true => Filed::Held,
            false => {
                self.decisions.insert(site, decision);
                Filed::Accepted
            }
        }
    }

    /// Take over the decisions `others` holds for the sites nothing here
    /// decided. A site decided on both sides keeps the decision filed here.
    pub fn adopt_missing(&mut self, others: Self) {
        for (site, decision) in others.decisions {
            self.decisions.entry(site).or_insert(decision);
        }
    }

    /// The decision filed for `site`, if any.
    pub fn get(&self, site: &S) -> Option<&Decision<L, T, F>> {
        self.decisions.get(site)
    }

    /// Every filed site with its decision, in site order.
    pub fn iter(&self) -> impl Iterator<Item = (&S, &Decision<L, T, F>)> {
        self.decisions.iter()
    }

    /// Close against the sites the program holds: `unproven()` lists those whose
    /// decision is a refusal, `acquired()` those with none filed.
    pub fn close(self, sites: impl IntoIterator<Item = S>) -> Closed<S> {
        let missing = sites
            .into_iter()
            .filter(|site| !self.decisions.contains_key(site))
            .collect();
        let unproven = self
            .decisions
            .into_iter()
            .filter(|(_, decision)| decision.is_unproven())
            .map(|(site, _)| site)
            .collect();
        Closed::from_parts(missing, unproven)
    }
}
