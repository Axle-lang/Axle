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

use crate::builder::{FnBuilder, IrError, IrResult};
use inkwell::basic_block::BasicBlock;
use inkwell::types::BasicTypeEnum;
use inkwell::values::BasicValueEnum;

/// A lowered branch: its value and the block it exits from, or `(None,
/// None)` when the branch terminated early (`return` / `throw` / `break`)
/// and never reached the merge.
pub type BranchOutcome<'ctx> = (Option<BasicValueEnum<'ctx>>, Option<BasicBlock<'ctx>>);

/// The 2-way diamond φ-seal.
pub struct Diamond;

impl Diamond {
    /// Land at the merge block (the builder is already positioned there)
    /// and synthesise the φ joining a `then` / `else` diamond of type
    /// `ty`, labelling the φ `phi_label`.
    ///
    /// Live-shape handling:
    /// - both branches live → 2-incoming φ (or the bare value when both
    ///   arms are the identical SSA value, sparing a redundant φ).
    /// - exactly one live → 1-incoming φ mirroring the live arm.
    /// - both dead → merge is unreachable; cap with `unreachable` and
    ///   return a zero of `ty` so the caller's slot stays type-correct.
    ///
    /// The caller is responsible for checking then/else type agreement
    /// beforehand (it owns the richer type-mismatch diagnostic).
    ///
    /// # Errors
    /// [`IrError::Shape`] when a branch claims a value but has no live
    /// exit block; propagates an inkwell builder error from the φ.
    pub fn seal<'ctx>(
        fb: &FnBuilder<'ctx, '_>,
        ty: BasicTypeEnum<'ctx>,
        then: BranchOutcome<'ctx>,
        els: BranchOutcome<'ctx>,
        phi_label: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        match (then.0, els.0) {
            (Some(tv), Some(ev)) => {
                let t_exit = require_exit(then.1)?;
                let e_exit = require_exit(els.1)?;
                // `cond ? v : v`: the value dominates the merge, so the
                // bare value is already valid there — skip the φ.
                if tv == ev {
                    return Ok(tv);
                }
                fb.phi(ty, &[(tv, t_exit), (ev, e_exit)], phi_label)
            }
            (Some(v), None) => {
                let exit = require_exit(then.1)?;
                fb.phi(ty, &[(v, exit)], phi_label)
            }
            (None, Some(v)) => {
                let exit = require_exit(els.1)?;
                fb.phi(ty, &[(v, exit)], phi_label)
            }
            (None, None) => {
                fb.unreachable()?;
                Ok(fb.zero_of(ty))
            }
        }
    }
}

/// A live branch with no exit block is a caller bug (it yielded a value
/// but the block holding it disappeared). Surface it as a typed error.
fn require_exit(exit: Option<BasicBlock<'_>>) -> IrResult<BasicBlock<'_>> {
    exit.ok_or_else(|| IrError::shape(NO_LIVE_EXIT))
}

/// See [`require_exit`]. Worded once so the refusal reads the same wherever
/// a branch's exit block turns out to be gone.
const NO_LIVE_EXIT: &str = "diamond branch produced a value without a live exit block";
