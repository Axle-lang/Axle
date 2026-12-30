//! Whether the value of a block is read.

use axle_hir::program::HirFunction;

/// Whether the value of the block the walk is about to enter is read.
///
/// A block's tail is its value, and an assignment in tail position is typed by
/// its target, so a tail store may be lifted into a statement only where nobody
/// reads the block's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum BlockPosition {
    /// A branch, a loop body, a `try` body: the tail's value is dropped.
    Statement,
    /// A block expression, or the body of a function that returns a value.
    Value,
}

impl BlockPosition {
    /// The position of `f`'s own body.
    pub(in super::super) fn of_body(f: &HirFunction) -> Self {
        if f.body_yields_value() {
            Self::Value
        } else {
            Self::Statement
        }
    }
}
