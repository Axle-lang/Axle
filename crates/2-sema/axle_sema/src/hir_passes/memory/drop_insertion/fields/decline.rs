//! Why the value a field store displaces is left alone.
//!
//! Entry: the clause of `field_store` that refused a release. Exit: the reason,
//! as the ledger withholds it and as the decision table declares the leak.

use axle_sema_kernel::ownership::decide::LeakReason;

/// Why the value a store displaces is left alone. Every arm leaks it on
/// purpose, and says which purpose.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum Decline {
    /// Whole-program eligibility refused the field: aliased out somewhere, a
    /// store that does not move a unique owner in, a base/derived view, or a
    /// refcounted slot.
    NotEligible,
    /// Re-reading the receiver is not free of effect, so the release cannot
    /// address the object the store does without evaluating it twice.
    ImpureReceiver,
    /// The store is the value of a block, so nothing can be placed after it:
    /// the release that follows a store has no position to run at.
    BlockValue,
    /// Nothing is displaced: the slot holds what `zero_init` left.
    FirstStore,
    /// A constructor store inside a branch or a nested block, where whether an
    /// earlier store ran is not known.
    NotStraightLine,
    /// A constructor store whose receiver is not `self`. The `stored` set names
    /// what **this** object's `zero_init` left unwritten, so a store into
    /// another object's field neither initialises this one nor may be treated
    /// as a move of a value this constructor placed.
    NotSelfReceiver,
    /// A constructor's first top-level store into a field something else may
    /// already have written: a store in a branch, or the base constructor for
    /// a field a base class declares. Whether a value is displaced is not known.
    EarlierWriteUnplaced,
}

impl Decline {
    /// Why the value is left unreleased, `None` when nothing was displaced.
    pub(super) fn leak_reason(self) -> Option<LeakReason> {
        match self {
            Decline::NotEligible => Some(LeakReason::DisplacedValueShared),
            Decline::ImpureReceiver
            | Decline::BlockValue
            | Decline::NotStraightLine
            | Decline::NotSelfReceiver
            | Decline::EarlierWriteUnplaced => Some(LeakReason::DisplacedStoreUnplaced),
            Decline::FirstStore => None,
        }
    }
}
