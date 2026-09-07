//! The two-way branch on a condition: [`CondBranch`] when both arms are
//! written, [`CondGuard`] when only one is, [`NullGuard`] when that one is a
//! null test.
//!
//! The three share their φ rules because they share their code: `NullGuard` is
//! a `CondGuard` with its condition and its edge chosen, and `CondGuard`'s
//! `seal` and `CondBranch`'s both end in [`Diamond::seal`]. Written apart they
//! would each have to re-derive which block a φ incoming names, which is the
//! one thing about this shape that is easy to get wrong.
//!
//! [`TagSwitch`](crate::tag_switch::TagSwitch) is the `n`-way sibling and this
//! follows its shape deliberately: `open`, fill, `close`, with the builder
//! left somewhere useful at each step. What it adds over the switch is the
//! join value, because a two-way branch is the shape a back end reaches for
//! when it wants one answer computed two ways.
//!
//! # The predecessor is the arm's exit, not its entry
//!
//! This is the whole reason the region owns the bookkeeping. An arm rarely
//! ends in the block it started in: it emits a guard of its own, a null test,
//! a nested branch — and the block that reaches the join is the last one, not
//! the first. A hand-rolled copy names the entry block in the φ because that
//! is the one it has a variable for, and LLVM then reports a φ whose incoming
//! block is not a predecessor: a malformed function, far from the site.
//!
//! `CondBranch` never asks the caller for a block. It reads the builder's
//! current position when the arm is sealed, which is by construction the block
//! the arm ends in, and it reads it again for the second arm. An arm that
//! terminated itself — a `return`, a `throw` — reaches the join through no
//! block at all, and contributes no φ incoming rather than a wrong one.
//!
//! # What the caller keeps
//!
//! The condition, the values, and the branch. The condition and the values
//! because they are what the region is *for*; the branch instruction because
//! which side is hot is a judgement about the program and this module has no
//! view on it — [`CondBranch::branch`] hands it back the way
//! [`NullGuard::branch`] does.

mod guard;
mod two_way;

pub use guard::{CondGuard, CondGuardLabels, GuardedEdge, NullGuard, NullGuardLabels};
pub use two_way::{CondBranch, CondBranchLabels};

use crate::builder::{FnBuilder, IrError, IrResult};
use inkwell::basic_block::BasicBlock;

/// The builder sits in no block, so the skip edge has no predecessor to name.
const GUARD_NO_ENTRY: &str = "CondGuard::open: the builder is in no block";

/// Branch the block the builder currently sits in to `join`, and report which
/// block that was — or `None` when it had terminated itself.
///
/// The one line every region here repeats, and the one it must not get wrong.
/// The exit block is read from the builder, never taken from a caller: an arm
/// that opened control flow of its own ends somewhere other than where it
/// started, and that last block is what a φ incoming must name. An arm that
/// terminated itself reaches the join through no block at all, so it owes no
/// branch — adding one would be a second terminator — and no φ incoming.
fn seal_arm_at<'ctx>(
    fb: &FnBuilder<'ctx, '_>,
    join: BasicBlock<'ctx>,
) -> IrResult<Option<BasicBlock<'ctx>>> {
    if fb.is_terminated() {
        return Ok(None);
    }
    let exit = fb.insert_block();
    fb.br(join)?;
    Ok(exit)
}

/// The block the builder sits in, refused when it sits in none.
///
/// A region's skip edge has no block of its own, so its φ predecessor is
/// whichever block the region opened from — a fact only the region holds by
/// the time the φ is assembled.
fn opening_block<'ctx>(fb: &FnBuilder<'ctx, '_>) -> IrResult<BasicBlock<'ctx>> {
    fb.insert_block()
        .ok_or_else(|| IrError::shape(GUARD_NO_ENTRY))
}
