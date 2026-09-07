//! Two-way branch regions: [`CondBranch`] when both arms are written,
//! [`CondGuard`] when only one is, [`NullGuard`] when that one is a null test.
//! [`TagSwitch`](crate::TagSwitch) is the `n`-way sibling.
//!
//! None of them asks a caller for a block. They ride
//! [`FnBuilder::branch_to`](crate::FnBuilder::branch_to), which reads the
//! builder's position when an arm is sealed: a φ incoming names where an arm
//! *ends*, and an arm that opened control flow of its own does not end where
//! it started. What each mistake looks like from LLVM is in
//! `.claude/docs/overview/kernels/ir-builder.md`.

mod guard;
mod two_way;

pub use guard::{CondGuard, CondGuardLabels, GuardedEdge, NullGuard, NullGuardLabels};
pub use two_way::{CondBranch, CondBranchElse, CondBranchLabels};
