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

/// A lowered branch: its value and the block it exits from, or `(None,
/// None)` when the branch terminated early (`return` / `throw` / `break`)
/// and never reached the merge.
pub type BranchOutcome<'ctx> = (Option<BasicValueEnum<'ctx>>, Option<Block<'ctx>>);

/// The 2-way diamond φ-seal.
pub struct Diamond;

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
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when an arm is malformed — a value with no edge to
    /// the merge, or an edge with no value. A `seal` is the close of a region
    /// that *answers* something, so every arm reaching the merge owes an
    /// incoming. Propagates an inkwell builder error from the φ.
    pub fn seal<'ctx>(
        fb: &FnBuilder<'ctx, '_>,
        ty: BasicTypeEnum<'ctx>,
        then: BranchOutcome<'ctx>,
        els: BranchOutcome<'ctx>,
        phi_label: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        match (Arm::read(then)?, Arm::read(els)?) {
            (Arm::Dead, Arm::Dead) => {
                fb.unreachable()?;
                Ok(fb.zero_of(ty))
            }
            (Arm::Live { value, block }, Arm::Dead) | (Arm::Dead, Arm::Live { value, block }) => {
                fb.phi(ty, &[(value, block)], phi_label)
            }
            (
                Arm::Live {
                    value: tv,
                    block: tb,
                },
                Arm::Live {
                    value: ev,
                    block: eb,
                },
            ) => {
                if tv == ev {
                    return Ok(tv);
                }
                fb.phi(ty, &[(tv, tb), (ev, eb)], phi_label)
            }
        }
    }
}

/// One side of the merge, as the seal reads it.
///
/// The [`BranchOutcome`] pair has four shapes and only two are meaningful, so
/// it is narrowed once here rather than matched on at each arm of the seal.
enum Arm<'ctx> {
    /// Never reached the merge: the arm returned, threw or broke.
    Dead,
    /// Reached it from `block`, carrying `value`.
    Live {
        value: BasicValueEnum<'ctx>,
        block: Block<'ctx>,
    },
}

impl<'ctx> Arm<'ctx> {
    /// Narrow an outcome, refusing the two shapes that describe no arm.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) naming which half is missing.
    fn read(outcome: BranchOutcome<'ctx>) -> IrResult<Self> {
        match outcome {
            (None, None) => Ok(Self::Dead),
            (Some(value), Some(block)) => Ok(Self::Live { value, block }),
            (Some(_), None) => Err(IrError::shape(VALUE_WITHOUT_EDGE)),
            (None, Some(_)) => Err(IrError::shape(EDGE_WITHOUT_VALUE)),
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
