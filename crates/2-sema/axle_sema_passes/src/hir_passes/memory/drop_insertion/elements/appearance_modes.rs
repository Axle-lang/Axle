//! The two modes the appearance walk ([`super::elem_disqualifier`]) runs in:
//! what a candidate leaving the scope whole means to the question asked.
//!
//! Each names one departure the walk may count as the end of the binding's
//! story rather than as an exposure: a `return` that hands the buffer to the
//! caller, or a call that hands it to an `own` parameter. Everything else stays
//! an appearance.

use axle_hir::expr::HirCallTarget;

/// What a `return <local>` means to this walk.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Returns {
    /// An appearance like any other: a scope-exit walk is not the buffer's only
    /// releaser.
    Keep,
    /// The buffer and its slots are handed to the caller together, and the
    /// caller's own walk is what the element proof is asked about.
    HandOver,
}

/// What handing a candidate whole to an `own` parameter means to this walk.
#[derive(Clone, Copy)]
pub(in super::super) enum OwnArgs<'a> {
    /// An appearance like any other: the walk asks about this scope's teardown.
    Keep,
    /// A departure, at the argument positions the predicate names: the
    /// question is whether the caller gave up a buffer whose objects it alone
    /// held, so the call that takes it is the end of the caller's story.
    HandOver(&'a dyn Fn(&HirCallTarget, usize) -> bool),
}

impl OwnArgs<'_> {
    /// `true` when `position` of a call to `target` is a departure.
    pub(super) fn hands_over(self, target: &HirCallTarget, position: usize) -> bool {
        match self {
            OwnArgs::Keep => false,
            OwnArgs::HandOver(slot) => slot(target, position),
        }
    }

    /// `true` when some call may take a candidate over, so a second name of an
    /// element can outlive the buffer it was read from.
    pub(super) fn may_hand_over(self) -> bool {
        match self {
            OwnArgs::Keep => false,
            OwnArgs::HandOver(_) => true,
        }
    }
}
