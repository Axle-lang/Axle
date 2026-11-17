//! Who owes the release of one allocation, and why a site is refused.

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
    /// The last drop of a counted object.
    Counted,
    /// Only the raising path: the block a constructor abandons by raising.
    Unwind,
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

/// Why a declared leak is not released.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeakReason {
    /// The constructor parks its receiver, so freeing the abandoned block would
    /// free storage something else now holds.
    ReceiverParked,
    /// The constructor could not be read, so nothing proves the block is free to
    /// release.
    ReceiverUnread,
    /// The value sits in a trait-typed slot whose implementers are open.
    OpenTraitSlot,
    /// A native routine owns the storage.
    NativeOwned,
    /// A handle was dropped without its closing call.
    HandleAbandoned,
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
pub struct Decision<L, T> {
    /// Who releases when the allocation completes normally.
    pub normal: ReleaseOwner<L, T>,
    /// Who releases when the constructor raises; `None` when it cannot.
    pub unwind: Option<ReleaseOwner<L, T>>,
}

impl<L, T> Decision<L, T> {
    /// `true` when either path ended in a refusal.
    pub fn is_unproven(&self) -> bool {
        self.normal.is_unproven() || self.unwind.as_ref().is_some_and(ReleaseOwner::is_unproven)
    }
}
