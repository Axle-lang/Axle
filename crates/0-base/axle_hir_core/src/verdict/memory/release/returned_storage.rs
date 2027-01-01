//! What a function leaves its caller holding: the one answer every release of a
//! call's result, or of a task's, is decided from.
//!
//! Entry: the return paths of a body, read by `drop_insertion`. Exit: a verdict
//! stamped on the function, which a reader asks instead of reading the body.

use crate::stamp::{PassId, Reason, Stamped};

/// What a call's result leaves the caller holding.
///
/// Ordered by strength, and the order is the fold: a single unproven path
/// makes the whole function [`Unproven`](ReturnedStorage::Unproven), and a
/// single transferred one takes [`FreshAlloc`](ReturnedStorage::FreshAlloc)
/// down to [`SoleOwner`](ReturnedStorage::SoleOwner).
///
/// The variants are declared weakest first: the derived order is the lattice's,
/// so a path's verdict is the `min` of its parts and a function climbs by `max`.
#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Debug,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum ReturnedStorage {
    /// Nothing proven. The result may alias storage the callee's owner still
    /// releases (`return this`, a returned field, a native body), so the caller
    /// registers no teardown for it.
    #[default]
    Unproven,
    /// Every return path yields storage the caller now solely owns, at least
    /// one of them by handing back an `own` parameter. The caller owes the
    /// release — but the pointer may be one it already held, so **no**
    /// `noalias`.
    SoleOwner,
    /// Every return path yields an allocation made on that path. Sole ownership
    /// *and* the malloc-style contract: based on no pointer that existed before
    /// the call.
    FreshAlloc,
}

impl ReturnedStorage {
    /// How many steps lie between the weakest verdict and the strongest.
    pub const HEIGHT: u32 = Self::FreshAlloc as u32 - Self::Unproven as u32;

    /// `true` when the caller is the result's only owner and owes its release.
    pub fn caller_solely_owns(self) -> bool {
        match self {
            ReturnedStorage::SoleOwner | ReturnedStorage::FreshAlloc => true,
            ReturnedStorage::Unproven => false,
        }
    }

    /// `true` when the result is also based on no pointer that existed before
    /// the call — the `noalias` precondition, which sole ownership alone does
    /// not give.
    pub fn is_fresh_alloc(self) -> bool {
        matches!(self, ReturnedStorage::FreshAlloc)
    }

    /// The verdict of a function whose paths yield `self` and `other`.
    pub fn meet(self, other: Self) -> Self {
        self.min(other)
    }

    /// `self` as `drop_insertion` stamps it, under the rule that proved it. An
    /// unproven verdict is the default, under no rule.
    pub const fn proven_by_return_paths(self) -> Stamped<Self> {
        let rule = match self {
            ReturnedStorage::Unproven => return Stamped::conservative(self),
            ReturnedStorage::SoleOwner => Reason::EveryReturnPathSoleOwner,
            ReturnedStorage::FreshAlloc => Reason::EveryReturnPathFreshAlloc,
        };
        Stamped::new(self, PassId::DropInsertion, rule)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEAKEST_FIRST: [ReturnedStorage; 3] = [
        ReturnedStorage::Unproven,
        ReturnedStorage::SoleOwner,
        ReturnedStorage::FreshAlloc,
    ];

    /// One weak path decides for the function, whichever side it is on.
    #[test]
    fn test_meet_is_the_weaker_of_two_paths() {
        for (rank, weaker) in WEAKEST_FIRST.into_iter().enumerate() {
            for stronger in WEAKEST_FIRST.into_iter().skip(rank) {
                assert_eq!(weaker.meet(stronger), weaker);
                assert_eq!(stronger.meet(weaker), weaker);
            }
        }
    }

    /// A handed-back `own` parameter is the caller's to release and is not fresh:
    /// reading one answer for the other leaks it, or puts `noalias` on it.
    #[test]
    fn test_sole_ownership_and_freshness_are_two_answers() {
        let answers =
            WEAKEST_FIRST.map(|storage| (storage.caller_solely_owns(), storage.is_fresh_alloc()));
        assert_eq!(answers, [(false, false), (true, false), (true, true)]);
    }

    /// A function nobody stamped proves nothing.
    #[test]
    fn test_default_is_the_verdict_that_releases_nothing() {
        assert_eq!(ReturnedStorage::default(), ReturnedStorage::Unproven);
        assert_eq!(
            ReturnedStorage::Unproven.proven_by_return_paths(),
            Stamped::default()
        );
    }

    /// Each proof is stamped under a rule of its own.
    #[test]
    fn test_each_proven_verdict_names_its_rule() {
        let rules = [ReturnedStorage::SoleOwner, ReturnedStorage::FreshAlloc]
            .map(|storage| storage.proven_by_return_paths().why);
        assert_eq!(
            rules,
            [
                Reason::EveryReturnPathSoleOwner,
                Reason::EveryReturnPathFreshAlloc
            ]
        );
    }
}
