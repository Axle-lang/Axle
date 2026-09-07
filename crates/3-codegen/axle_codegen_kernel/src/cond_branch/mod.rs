//! The two-way branch on a condition: [`CondBranch`] when both arms are
//! written, [`CondGuard`] when only one is, [`NullGuard`] when that one is a
//! null test.
//!
//! [`TagSwitch`](crate::TagSwitch) is the `n`-way sibling and this follows its
//! shape deliberately: `open`, fill, close, with the builder left somewhere
//! useful at each step. What these add over the switch is the join value.
//!
//! # The φ predecessor is the arm's exit, not its entry
//!
//! This is the whole reason the regions own the bookkeeping, and the one thing
//! about the shape that is easy to get wrong. An arm rarely ends in the block
//! it started in: it emits a guard of its own, a null test, a nested branch —
//! and the block that reaches the join is the last one. A hand-rolled copy
//! names the entry block in the φ because that is the one it has a variable
//! for, and LLVM then reports a φ whose incoming block is not a predecessor: a
//! malformed function, far from the site.
//!
//! None of the three ever asks a caller for a block: they ride
//! [`FnBuilder::branch_to`], which reads the builder's position at the moment
//! the arm is sealed. An arm that terminated itself reaches the join through no
//! block at all and contributes no φ incoming rather than a wrong one.

mod guard;
mod two_way;

pub use guard::{CondGuard, CondGuardLabels, GuardedEdge, NullGuard, NullGuardLabels};
pub use two_way::{CondBranch, CondBranchElse, CondBranchLabels};
