//! [`Diamond`] — the φ that joins two branches at a merge block, decoupled
//! from any HIR carrier.
//!
//! The caller lowers each branch (reading the HIR — the caller's job) and
//! hands [`Diamond::seal`] the resulting `(value, exit_block)` pairs; this
//! module only assembles the φ, and the builder must already be positioned at
//! the merge block.
//!
//! The regions *above* this seal — the ones that append the blocks, emit the
//! branch and take those exit blocks from the builder rather than from the
//! caller — live in [`cond_branch`](crate::cond_branch). Every one of them
//! ends here.

use inkwell::types::BasicTypeEnum;
use inkwell::values::BasicValueEnum;

use crate::builder::{FnBuilder, IrError, IrResult};
use crate::ir::Block;

/// One side of the merge: whether the arm reached it, and with what.
///
/// A value with no edge to carry it has no spelling here — it would name an
/// incoming block that is not a predecessor, which `verify()` rejects far from
/// the arm that lost its block. The value stays optional inside `Reached`
/// because a region that only rejoins produces none; whether that is wrong is
/// the close's to say, not the type's.
pub(crate) enum BranchOutcome<'ctx> {
    /// Never reached the merge: the arm returned, threw or broke.
    Dead,
    /// Reached it from `block`.
    Reached {
        /// The block the arm ends in, which is the φ's incoming — not the
        /// block it started in, which an arm that opened control flow of its
        /// own has already left.
        block: Block<'ctx>,
        /// What it produced there, when the region answers something.
        value: Option<BasicValueEnum<'ctx>>,
    },
}

impl<'ctx> BranchOutcome<'ctx> {
    /// Read an arm out of what the builder answered: the block it ended in,
    /// and the value it produced there.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) for the one combination
    /// that describes no arm — a value whose block is gone.
    pub(crate) fn read(
        value: Option<BasicValueEnum<'ctx>>,
        block: Option<Block<'ctx>>,
    ) -> IrResult<Self> {
        match (value, block) {
            (None, None) => Ok(Self::Dead),
            (value, Some(block)) => Ok(Self::Reached { block, value }),
            (Some(_), None) => Err(IrError::shape(VALUE_WITHOUT_EDGE)),
        }
    }

    /// The arm as the φ needs it: a value and the block it comes from.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the arm rejoined
    /// without a value. The merge then has a predecessor with no incoming,
    /// which `verify()` reports far from the arm that skipped it.
    fn incoming(self) -> IrResult<Option<(BasicValueEnum<'ctx>, Block<'ctx>)>> {
        match self {
            Self::Dead => Ok(None),
            Self::Reached {
                block,
                value: Some(value),
            } => Ok(Some((value, block))),
            Self::Reached { value: None, .. } => Err(IrError::shape(EDGE_WITHOUT_VALUE)),
        }
    }
}

/// The 2-way diamond φ-seal.
pub(crate) struct Diamond;

impl Diamond {
    /// Land at the merge block (the builder is already positioned there)
    /// and synthesise the φ joining a `then` / `else` diamond of type `ty`,
    /// labelling the φ `phi_label`.
    ///
    /// The decision is taken on **which arms reached the merge**, never on
    /// which carried a value. Those are different questions and reading the
    /// second for the first is how a φ ends up with one incoming against two
    /// predecessors — valid to construct, rejected by `verify()` far from the
    /// arm that skipped its value.
    ///
    /// - both arms dead → the merge is unreachable; cap it with `unreachable`
    ///   and answer a zero of `ty` so the caller's slot stays type-correct.
    /// - one arm live → a one-incoming φ, matching the merge's one predecessor.
    /// - both live → a two-incoming φ, or the bare value when both arms yield
    ///   the identical SSA value (which then dominates the split, and so the
    ///   merge, sparing a redundant φ).
    ///
    /// The caller is responsible for checking then/else type agreement
    /// beforehand (it owns the richer type-mismatch diagnostic).
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when an arm rejoined with
    /// no value: a `seal` answers something, so every arm reaching the merge
    /// owes an incoming. Propagates an inkwell builder error from the φ.
    pub(crate) fn seal<'ctx>(
        fb: &FnBuilder<'ctx, '_>,
        ty: BasicTypeEnum<'ctx>,
        then: BranchOutcome<'ctx>,
        els: BranchOutcome<'ctx>,
        phi_label: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        match (then.incoming()?, els.incoming()?) {
            (None, None) => {
                fb.unreachable()?;
                Ok(fb.zero_of(ty))
            }
            (Some(one), None) | (None, Some(one)) => fb.phi(ty, &[one], phi_label),
            (Some((tv, tb)), Some((ev, eb))) => {
                if tv == ev {
                    return Ok(tv);
                }
                fb.phi(ty, &[(tv, tb), (ev, eb)], phi_label)
            }
        }
    }
}

/// The arm yielded a value but the block holding it is gone, so the φ would
/// name an incoming block that is not a predecessor.
const VALUE_WITHOUT_EDGE: &str = "diamond arm produced a value without a live exit block";

/// The arm branched to the merge but supplied nothing for the φ. The merge
/// then has a predecessor with no incoming — invalid IR that `verify()`
/// reports far from the arm, which is why it is refused here.
const EDGE_WITHOUT_VALUE: &str = "diamond arm reached the merge with no value for the phi";
