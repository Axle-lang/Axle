//! `HirLoopGuardRanges` — the intervals `range` proved for the two operands of a
//! `while` guard.
//!
//! # Pipeline role
//!
//! A guard `i <= n` bounds a loop's trip count only when both operands have a
//! bounded interval: `i` where the loop is entered, `n` at every test. The range
//! interpretation is the one place that holds both, so it records them here and
//! a later pass (`hir_analyses::short_trip`) turns them into a verdict. Nothing
//! reads the table in codegen.
//!
//! Absence reads as "nothing proven": a guard without an entry is never refined.

use axle_sema_kernel::interval::Interval;

/// The interval of each side of a comparison.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuardOperands {
    /// The left operand of the comparison.
    pub lhs: Interval,
    /// The right operand of the comparison.
    pub rhs: Interval,
}

impl GuardOperands {
    /// The operands covering both `self` and `other`.
    fn join(self, other: Self) -> Self {
        Self {
            lhs: self.lhs.join(other.lhs),
            rhs: self.rhs.join(other.rhs),
        }
    }
}

/// What was proven about a loop guard's operands, at two program points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HirLoopGuardRanges {
    /// The operands when the loop is entered, before any iteration ran — the
    /// only point at which a counter still holds its starting value.
    pub first_test: GuardOperands,
    /// The operands covering every test of the guard, entry included.
    pub every_test: GuardOperands,
}

impl HirLoopGuardRanges {
    /// The ranges covering both `self` and `other`.
    ///
    /// A guard interpreted twice in one pass (a `try` body replayed under its
    /// catch state) answers for both runs, never only the last.
    pub fn join(self, other: Self) -> Self {
        Self {
            first_test: self.first_test.join(other.first_test),
            every_test: self.every_test.join(other.every_test),
        }
    }
}
