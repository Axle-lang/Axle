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
//! None of the three ever asks a caller for a block. [`seal_arm_at`] reads the
//! builder's position at the moment the arm is sealed, which is by
//! construction the block the arm ends in; an arm that terminated itself — a
//! `return`, a `throw` — reaches the join through no block at all and
//! contributes no φ incoming rather than a wrong one. The three share that one
//! copy, so they cannot answer the question differently.

mod guard;
mod two_way;

pub use guard::{CondGuard, CondGuardLabels, GuardedEdge, NullGuard, NullGuardLabels};
pub use two_way::{CondBranch, CondBranchElse, CondBranchLabels};

use crate::builder::{FnBuilder, IrResult};
use crate::diamond::BranchOutcome;
use inkwell::basic_block::BasicBlock;
use inkwell::values::BasicValueEnum;

/// Branch the block the builder currently sits in to `join`, and report what
/// that arm contributes to the φ.
///
/// A live arm contributes its value and the block it reached the join from — see
/// the module doc for why that block is read here rather than taken from the
/// caller. A terminated one owes no branch (a second terminator is invalid IR)
/// and contributes `(None, None)`, which is [`crate::Diamond::seal`]'s spelling
/// for a branch with nowhere to come from. Pairing the value with the exit
/// happens here so no region has to remember to drop the value of a dead arm.
fn seal_arm_at<'ctx>(
    fb: &FnBuilder<'ctx, '_>,
    join: BasicBlock<'ctx>,
    value: Option<BasicValueEnum<'ctx>>,
) -> IrResult<BranchOutcome<'ctx>> {
    if fb.is_terminated() {
        return Ok((None, None));
    }
    let exit = fb.insert_block();
    fb.br(join)?;
    Ok((exit.and(value), exit))
}
