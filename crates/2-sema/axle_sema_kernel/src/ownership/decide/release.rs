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

/// Who releases the block a constructor abandons by raising.
///
/// Its own type rather than a variant of [`ReleaseOwner`]: the raising path
/// never refuses and never names a flag or a join, and the normal path never
/// answers with the allocation's own release of an unbuilt object.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum UnwindOwner<F> {
    /// The allocation releases its own block, the object being unbuilt and
    /// nothing else naming it. Before that, the constructor releases each of
    /// `fields` it had written on every path to the raise: the block carries no
    /// record of which fields were written, so a field is released only at a
    /// raise its store dominates.
    Allocation {
        /// The fields the constructor owes a release on the raising path.
        fields: Vec<F>,
    },
    /// Declared to be left unreleased, never silently: neither the block nor
    /// any field.
    Leaked {
        /// Why nothing is released.
        reason: LeakReason,
    },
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
    /// No escape verdict reached the site, so nothing proves who owns it: the
    /// walk takes the leak rather than guess.
    EscapeUnproven,
    /// A native routine owns the storage.
    NativeOwned,
    /// A handle was dropped without its closing call.
    HandleAbandoned,
    /// A second holder may name the value a store displaces, so releasing it
    /// at the store would free storage that holder still reads.
    DisplacedValueShared,
    /// The store has no place for the release of the value it displaces: the
    /// place cannot be read twice without effect, the store is a block's value,
    /// or it sits where whether an earlier store ran is not known.
    DisplacedStoreUnplaced,
    /// A raising constructor wrote the field somewhere other than the
    /// statement list of its own body, so whether the store ran before a given
    /// raise is not known.
    FieldWrittenOffSpine,
    /// The reclaim that examined the store proved no release of the value it
    /// displaces: the target is not proven its sole owner, the new value may
    /// be that value, or the reclaim has no release for its kind. Leaving it
    /// costs a leak where a guess could cost a double free.
    DisplacedOwnerUnproven,
    /// The value is written into a name under a branch or a loop, where a
    /// release at the name's exit would also run on the paths that skipped
    /// the store, over a value the name does not own there.
    StoredOffTheDeclaringBlock,
    /// An array buffer built where it is read — lent to a call that does not
    /// keep it, or read for one value — that no name holds: there is nothing
    /// to file its release against.
    UnnamedTemporary,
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

impl Refusal {
    /// What the refusal says, for the diagnostic that reports it.
    pub fn describe(self) -> &'static str {
        match self {
            Refusal::NoRuleClaimed => {
                "the value outlives its frame and no departure accounts for it"
            }
            Refusal::TwoRulesClaimed => "two departures on one path each claim the release",
            Refusal::MixedArms => "exclusive branches answer with different kinds of owner",
        }
    }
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
