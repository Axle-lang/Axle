//! What the loop-invariant-divisor walk concludes about one division.
//!
//! Entry: a signed `i64` division or remainder inside a loop, with its divisor
//! and whether a truncating cast wraps it. Exit: a [`DivisorVerdict`]. The stamp
//! is written from `Invariant` alone and the journal line is filed from the same
//! value, so the two cannot disagree about a site.

use axle_hir_core::ids::{FunctionId, HirNodeId};

/// The conclusion about one division.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DivisorVerdict {
    /// No enclosing loop changes the divisor: its magic multiplier can be
    /// computed once in the preheader.
    Invariant,
    /// The divisor may differ between iterations.
    Varies(Variance),
    /// The quotient is truncated to a narrower integer, the array-index idiom
    /// the range analysis owns.
    TruncatedToIndex,
}

/// Why a divisor may differ between iterations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Variance {
    /// A local an enclosing loop assigns, or declares afresh each iteration.
    AssignedInLoop,
    /// A binding whose address is taken, so it can change through the alias.
    AddressTaken,
    /// Neither a parameter nor a local: a literal, a field or a computed value.
    NotAParameterOrLocal,
}

impl DivisorVerdict {
    /// `true` when the division is stamped for the magic-multiply sequence.
    pub(super) fn stamps_the_magic_multiply(self) -> bool {
        matches!(self, DivisorVerdict::Invariant)
    }
}

/// Where a verdict was reached: the function and the division node.
#[derive(Debug, Clone, Copy)]
pub(super) struct DivisionSite {
    /// The function whose body holds the division.
    pub(super) function: FunctionId,
    /// The division or remainder node.
    pub(super) node: HirNodeId,
}
