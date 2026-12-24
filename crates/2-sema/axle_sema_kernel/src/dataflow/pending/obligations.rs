//! The set of obligations a program point still owes.
//!
//! An obligation is something opened at one node and owed a settling at every
//! way out: a task launched and awaited, a lock taken and released. The set is
//! the state the forward solve carries, so it is a [`Lattice`] under union —
//! the order in which *more owed* is *higher*, because a path that still owes
//! something is the one a merge must not forget.
//!
//! The set holds what is open, not what the graph names: a body that awaits
//! each task before the next one carries one element however many it launches,
//! and no number of them is too many.
//!
//! Language-agnostic (L0, R-09): an obligation is a bare index.

use std::collections::BTreeSet;

use crate::dataflow::lattice::Lattice;

/// One obligation, named by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObligationId(pub u32);

/// A set of obligations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenObligations {
    /// These, and no other.
    Named(BTreeSet<ObligationId>),
    /// Any of them: the answer of a point nothing is known about.
    Any,
}

impl OpenObligations {
    /// The set naming exactly `ids`.
    pub fn of(ids: &[ObligationId]) -> Self {
        Self::Named(ids.iter().copied().collect())
    }

    /// `true` when nothing is owed.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Named(named) => named.is_empty(),
            Self::Any => false,
        }
    }

    /// `true` when the two sets may share an obligation.
    pub fn intersects(&self, other: &Self) -> bool {
        !self.common_with(other).is_empty()
    }

    /// Everything in `self` or `other`.
    pub fn union(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Named(ours), Self::Named(theirs)) => Self::Named(ours | theirs),
            (Self::Any, _) | (_, Self::Any) => Self::Any,
        }
    }

    /// Everything in `self` that is not in `other`. Settling a few of
    /// [`Self::Any`] leaves any of the rest open, and settling
    /// [`Self::Any`] settles nothing by name.
    pub fn without(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Named(ours), Self::Named(theirs)) => Self::Named(ours - theirs),
            (ours, Self::Any) | (ours @ Self::Any, Self::Named(_)) => ours.clone(),
        }
    }

    /// Everything both sets hold.
    pub fn common_with(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Named(ours), Self::Named(theirs)) => Self::Named(ours & theirs),
            (Self::Any, both) | (both, Self::Any) => both.clone(),
        }
    }
}

impl Lattice for OpenObligations {
    fn bottom() -> Self {
        Self::Named(BTreeSet::new())
    }

    fn top() -> Self {
        Self::Any
    }

    fn join(&self, other: &Self) -> Self {
        self.union(other)
    }

    fn le(&self, other: &Self) -> bool {
        match (self, other) {
            (_, Self::Any) => true,
            (Self::Any, Self::Named(_)) => false,
            (Self::Named(ours), Self::Named(theirs)) => ours.is_subset(theirs),
        }
    }
}
