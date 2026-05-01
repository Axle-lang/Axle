//! Numeric error codes — one variant per `Exxxx` slot.
//!
//! Retired codes (E0007, E0010-E0012) were only produced by
//! constructor helpers that no pass actually called; their slots
//! are reservable for future re-use.

use std::fmt;

/// Semantic error code for classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    E0001, // Type mismatch
    E0002, // Undefined variable
    E0003, // Duplicate declaration
    E0004, // Cannot assign to immutable / access violation
    E0005, // Unhandled exception
    E0006, // Wrong number of arguments
    E0008, // Break outside loop
    E0009, // Return type mismatch
    E0013, // Continue outside loop
    E0014, // Undefined type
    E0015, // Method not found on type
    E0016, // Field not found on type
    E0017, // Undefined namespace
    E0018, // Callee expression is not callable
    E0019, // Division by zero (literal RHS)
    E0021, // Unreachable code after a terminator
    E0280, // own<T> parameter used more than once
    E0281, // mut<T> parameter declared but never mutated
    E0282, // Refcount operation on non-refcounted type
    // ── Bounds checking (audit `axle_bounds_check_audit.md`).
    /// Index proven out of bounds (literal or static range overflows).
    E0293,
    /// Index proven negative.
    E0294,
    /// Index not statically provable; user must add an `if` guard.
    E0295,
    // ── Vague-4 flow-sensitive ownership diagnostics
    //    (`AXLE_REARCHITECTURE.md` §3.7).
    /// `own<T>` consumed multiple times along a control-flow path.
    /// Refines E0280 with branch-awareness.
    E0501,
    /// `own<T>` argument transferred from a binding the caller only
    /// borrowed. The caller can't move what it doesn't own.
    E0504,
    /// Conditional consume: one branch consumed the binding, another
    /// reached past it without consuming, and a later read merges
    /// them into a `MaybeConsumed` state.
    E0505,
    /// Use after free — a binding read after `free(x)` has dropped it.
    E0506,
    /// Refcount imbalance — `__retain(x)` calls outnumber
    /// `__release(x)` calls (or vice versa) on a binding.
    E0508,
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}
