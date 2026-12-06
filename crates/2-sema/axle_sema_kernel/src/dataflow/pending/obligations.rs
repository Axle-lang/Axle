//! The set of obligations a program point still owes, as a bitmask lattice.
//!
//! An obligation is something opened at one node and owed a settling at every
//! way out: a task launched and awaited, a lock taken and released. The set is
//! the state the forward solve carries, so it is a [`Lattice`] under union —
//! the order in which *more owed* is *higher*, because a path that still owes
//! something is the one a merge must not forget.
//!
//! Language-agnostic (L0, R-09): an obligation is a bare index.

use crate::dataflow::lattice::Lattice;

/// The most obligations one graph may carry — the width of the mask. A graph
/// that names more is refused ([`super::PendingRefusal::TooManyObligations`]),
/// never truncated.
pub const MAX_OBLIGATIONS: usize = u128::BITS as usize;

/// One obligation, named by the caller. Ids are dense from `0`; the engine
/// refuses an id at or past [`MAX_OBLIGATIONS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObligationId(pub u32);

impl ObligationId {
    /// The mask holding only this obligation, or `None` when it does not fit.
    fn mask(self) -> Option<u128> {
        1u128.checked_shl(self.0)
    }
}

/// A set of obligations, one bit each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenObligations {
    bits: u128,
}

impl OpenObligations {
    /// The set naming exactly `ids`, or `None` when one does not fit the mask.
    #[must_use = "`None` means an obligation does not fit the mask"]
    pub fn of(ids: &[ObligationId]) -> Option<Self> {
        Self::fitting(ids).ok()
    }

    /// The set naming `ids`, or the first id that does not fit the mask.
    pub fn fitting(ids: &[ObligationId]) -> Result<Self, ObligationId> {
        ids.iter().try_fold(Self::default(), |set, &id| {
            let mask = id.mask().ok_or(id)?;
            Ok(Self {
                bits: set.bits | mask,
            })
        })
    }

    /// `true` when nothing is owed.
    pub fn is_empty(&self) -> bool {
        self.bits == 0
    }

    /// How many obligations the set holds.
    pub fn count(&self) -> usize {
        self.bits.count_ones() as usize
    }

    /// `true` when the two sets share an obligation.
    pub fn intersects(&self, other: &Self) -> bool {
        self.bits & other.bits != 0
    }

    /// Everything in `self` or `other`.
    pub fn union(&self, other: &Self) -> Self {
        Self {
            bits: self.bits | other.bits,
        }
    }

    /// Everything in `self` that is not in `other`.
    pub fn without(&self, other: &Self) -> Self {
        Self {
            bits: self.bits & !other.bits,
        }
    }

    /// Everything both sets hold.
    pub fn common_with(&self, other: &Self) -> Self {
        Self {
            bits: self.bits & other.bits,
        }
    }
}

impl Lattice for OpenObligations {
    fn bottom() -> Self {
        Self { bits: 0 }
    }

    fn top() -> Self {
        Self { bits: u128::MAX }
    }

    fn join(&self, other: &Self) -> Self {
        self.union(other)
    }

    fn le(&self, other: &Self) -> bool {
        self.without(other).is_empty()
    }
}
