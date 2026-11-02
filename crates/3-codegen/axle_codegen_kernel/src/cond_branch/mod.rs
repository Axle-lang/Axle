//! Two-way branch regions: [`CondBranch`] when both arms are written,
//! [`CondGuard`] when only one is, [`NullGuard`] when that one is a null test,
//! [`GuardChain`] when a failure falls to the next test.
//! [`TagSwitch`](crate::regions::TagSwitch) is the `n`-way sibling.
//!
//! None of them asks a caller for a block. They ride
//! [`FnBuilder::branch_to`](crate::ir::FnBuilder::branch_to), which reads the
//! builder's position when an arm is sealed: a φ incoming names where an arm
//! *ends*, and an arm that opened control flow of its own does not end where
//! it started. Naming its entry block instead builds a φ whose predecessor is
//! not one, which `verify()` reports far from the arm that named it.

mod guard;
mod guard_chain;
mod two_way;

pub use guard::{CondGuard, CondGuardLabels, GuardedEdge, NullGuard, NullGuardLabels};
pub use guard_chain::{GuardChain, GuardChainLabels};
pub use two_way::{CondBranch, CondBranchElse, CondBranchLabels};
