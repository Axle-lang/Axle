//! What an interval analysis proved about a value.
//!
//! [`ProvenRange`] is carried by the two positions codegen reads a proven bound
//! at — a call argument, and a division operand; written by `axle_sema`'s range
//! analysis and narrowed by its assume-utility filter.

use axle_sema_kernel::interval::Interval;

/// What the interval analysis proved about one value, and whether the proof is
/// worth telling the optimiser.
///
/// # Why the inert state is a variant and not a second table
///
/// A proven interval is announced to the optimiser as an assumption, which costs
/// two compares and two assumption calls at the site. That buys a folded guard
/// when the callee acts on the value, and buys nothing when it merely stores it.
/// Expressing "proven but not worth announcing" as a *negative set filtering a
/// positive one* takes two containers to describe one state, and makes a value
/// that is absent from both indistinguishable from a value nothing was proven
/// about.
///
/// # Which way "conservative" runs
///
/// [`ProvenRange::Unknown`] announces nothing, so every guard downstream stays.
/// It protects against handing the optimiser a bound that does not hold — an
/// assumption that is false licenses arbitrary miscompilation of everything
/// reachable from it — and it costs the guards the bound would have folded away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProvenRange {
    /// Nothing proven. The default, and what an un-run analysis leaves behind.
    #[default]
    Unknown,
    /// A proven interval, worth announcing to the optimiser.
    Proven(Interval),
    /// A proven interval that is **inert** at this site: nothing the value
    /// reaches compares it, branches on it, or indexes with it, here or through
    /// any call that can carry it. The bound holds; announcing it would only
    /// cost instructions.
    ProvenButInert(Interval),
}

impl ProvenRange {
    /// The proven interval, whether or not it is worth announcing. `None` when
    /// nothing was proven.
    ///
    /// A consumer that wants the *fact* reads this; a consumer that wants to
    /// know whether to emit an assumption reads [`Self::to_announce`].
    pub fn interval(self) -> Option<Interval> {
        match self {
            ProvenRange::Unknown => None,
            ProvenRange::Proven(i) | ProvenRange::ProvenButInert(i) => Some(i),
        }
    }

    /// The interval to announce to the optimiser, or `None` when there is
    /// nothing to announce or nothing that would act on it.
    pub fn to_announce(self) -> Option<Interval> {
        match self {
            ProvenRange::Unknown | ProvenRange::ProvenButInert(_) => None,
            ProvenRange::Proven(i) => Some(i),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_proven_range_default_announces_nothing() {
        // A false assumption licenses arbitrary miscompilation; an absent one
        // only keeps a guard.
        let r = ProvenRange::default();
        assert_eq!(r, ProvenRange::Unknown);
        assert_eq!(r.interval(), None);
        assert_eq!(r.to_announce(), None);
    }

    #[test]
    fn test_proven_range_inert_keeps_the_fact_and_withholds_the_announcement() {
        // The state two tables could not express: proven, and deliberately not
        // announced.
        let i = Interval::range(0, 10);
        let r = ProvenRange::ProvenButInert(i);
        assert_eq!(r.interval(), Some(i));
        assert_eq!(r.to_announce(), None);
    }

    #[test]
    fn test_proven_range_proven_is_announced() {
        let i = Interval::range(0, 10);
        assert_eq!(ProvenRange::Proven(i).to_announce(), Some(i));
    }
}
