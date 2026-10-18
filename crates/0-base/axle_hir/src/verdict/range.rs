//! What an interval analysis proved about a value.
//!
//! [`ProvenRange`] is carried by the two positions codegen reads a proven bound
//! at — a call argument, and a division operand; written by `axle_sema`'s range
//! analysis and narrowed by its assume-utility filter.

use axle_common::IntKind;
use axle_sema_kernel::interval::{Interval, POS_INF};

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

    /// This proof restricted to the values a `kind` can hold.
    ///
    /// A range analysis models the mathematical integer, so a bound can exceed
    /// the window of the type the value lives in (`[0, 300]` for a `u8`). The
    /// value cannot, so the meet with the window is still a proof, and it is the
    /// only form a consumer that states the bound at the value's width can
    /// accept: a bound the width cannot hold is not an optimisation to skip but
    /// a falsehood to refuse.
    pub fn clamped_to(self, kind: IntKind) -> ProvenRange {
        let window = Interval::of_kind(kind);
        match self {
            ProvenRange::Unknown => ProvenRange::Unknown,
            ProvenRange::Proven(i) => ProvenRange::Proven(i.meet(window)),
            ProvenRange::ProvenButInert(i) => ProvenRange::ProvenButInert(i.meet(window)),
        }
    }

    /// The bounds to announce to the optimiser, or `None` when there is nothing
    /// to announce or nothing that would act on it.
    ///
    /// ⊥ is withheld: it proves nothing concrete about a runtime value, and the
    /// site is dead anyway. So is a lower bound below zero: the consumers are a
    /// callee's `index < 0` guard and its upper bound, and a negative or
    /// unbounded floor is the interval's `-inf`, not one worth a compare.
    pub fn to_announce(self) -> Option<AnnouncedRange> {
        let ProvenRange::Proven(Interval::Range { lo, hi }) = self else {
            return None;
        };
        (lo >= 0).then_some(AnnouncedRange {
            floor: lo,
            ceiling: (hi != POS_INF).then_some(hi),
        })
    }
}

/// The non-negative bounds of a proven range, as an optimiser assumption states
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnnouncedRange {
    /// The proven lower bound, never negative.
    pub floor: i128,
    /// The proven upper bound; `None` when the interval is unbounded above.
    pub ceiling: Option<i128>,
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
        let announced = ProvenRange::Proven(Interval::range(0, 10)).to_announce();
        assert_eq!(
            announced,
            Some(AnnouncedRange {
                floor: 0,
                ceiling: Some(10)
            })
        );
    }

    #[test]
    fn test_proven_range_clamped_to_a_byte_never_exceeds_the_window() {
        let wide = ProvenRange::Proven(Interval::range(0, 300));
        assert_eq!(
            wide.clamped_to(IntKind::U8),
            ProvenRange::Proven(Interval::range(0, 255))
        );
        assert_eq!(
            ProvenRange::ProvenButInert(Interval::range(0, 300)).clamped_to(IntKind::U8),
            ProvenRange::ProvenButInert(Interval::range(0, 255))
        );
        assert_eq!(
            ProvenRange::Unknown.clamped_to(IntKind::U8),
            ProvenRange::Unknown
        );
        let inside = ProvenRange::Proven(Interval::range(1, 200));
        assert_eq!(inside.clamped_to(IntKind::U8), inside);
        assert_eq!(
            ProvenRange::Proven(Interval::range(300, 400))
                .clamped_to(IntKind::U8)
                .to_announce(),
            None,
            "a range disjoint from the window is bottom, which announces nothing"
        );
    }

    #[test]
    fn test_proven_range_unbounded_above_announces_only_the_floor() {
        let announced = ProvenRange::Proven(Interval::range(3, POS_INF)).to_announce();
        assert_eq!(
            announced,
            Some(AnnouncedRange {
                floor: 3,
                ceiling: None
            })
        );
    }

    #[test]
    fn test_proven_range_negative_floor_and_bottom_announce_nothing() {
        assert_eq!(
            ProvenRange::Proven(Interval::range(-1, 10)).to_announce(),
            None
        );
        assert_eq!(ProvenRange::Proven(Interval::empty()).to_announce(), None);
    }
}
