//! Who owes the release of one allocation, and why a site is refused.

use axle_hir_core::verdict::{LeakReason, UnwindOwner};

/// Who owes the release of one allocation. No variant means "nobody".
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseOwner<L, T> {
    /// The scope exit of the allocating frame.
    Frame,
    /// The scope exit, guarded by a runtime drop flag.
    FrameFlagged {
        /// The flag the exit tests.
        flag: L,
    },
    /// The frame, once a join hands the value back.
    FrameAfterJoin {
        /// The join that returns it.
        join: T,
    },
    /// The launched task.
    Task,
    /// A callee whose `own` parameter took the value.
    Callee,
    /// The container slot the value was moved into.
    Container,
    /// The owning class's destructor, the value being stored in its field.
    Field,
    /// A holder the departure proves without naming.
    HandedOn,
    /// The `drop` the program writes, where it is written.
    Dropped,
    /// The last drop of a counted object.
    Counted,
    /// The store that displaces the value: it releases what it ended, once the
    /// value it places has been evaluated. A store into a slot nothing wrote
    /// ends no value, and so releases nothing.
    StoreReclaims,
    /// The tier the storage lives in: nothing releases the allocation itself,
    /// the tier hands the bytes back as a whole.
    TierReclaims {
        /// Which tier.
        tier: ReclaimingTier,
    },
    /// Declared to be left unreleased, never silently.
    Leaked {
        /// Why the storage is not released.
        reason: LeakReason,
    },
    /// No rule claimed the site: a refusal a verifier rejects.
    Unproven {
        /// Why no single rule claimed it.
        reason: Refusal,
    },
}

impl<L, T> ReleaseOwner<L, T> {
    /// `true` for the refusal, the one verdict that is not an answer.
    pub fn is_unproven(&self) -> bool {
        matches!(self, ReleaseOwner::Unproven { .. })
    }
}

/// A tier that reclaims everything placed in it without a release per value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReclaimingTier {
    /// The slot of the allocating frame, popped with the frame.
    FrameSlot,
    /// The arena, rewound when its scope ends.
    ArenaRewind,
}

/// Why a site is refused rather than answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// The value outlives its frame and no departure accounts for it.
    NoRuleClaimed,
    /// Two departures on one path each claim the release.
    TwoRulesClaimed,
    /// Exclusive branches answer with different kinds of owner: a transfer on
    /// one, a count, a join or a declared leak on another. No single owner
    /// covers both paths.
    MixedArms,
}

/// The verdict for one site: the owner on the normal path and, when the
/// constructor may raise, the owner on the raising path.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision<L, T, F> {
    /// Who releases when the allocation completes normally.
    pub normal: ReleaseOwner<L, T>,
    /// Who releases when the constructor raises; `None` when it cannot.
    pub unwind: Option<UnwindOwner<F>>,
}

impl<L, T, F> Decision<L, T, F> {
    /// `true` when the normal path ended in a refusal; the raising path has no
    /// refusal to end in.
    pub fn is_unproven(&self) -> bool {
        self.normal.is_unproven()
    }
}
