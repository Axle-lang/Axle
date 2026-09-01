//! The two 2-way control-flow shapes, decoupled from any HIR carrier.
//!
//! [`Diamond`] centralises the "join two branches at a merge block with a
//! φ" pattern. The caller lowers each branch (reading the HIR — the
//! caller's job) and hands `Diamond::seal` the resulting
//! `(value, exit_block)` pairs; this module only assembles the φ. The
//! builder must already be positioned at the merge block.
//!
//! [`NullGuard`] is the valueless half of the same geometry: one branch
//! does the work, the other skips straight to the join, and no φ is owed
//! because nothing is produced. It owns the blocks and the branch, so a
//! caller writes what to guard rather than how to wire it.

use crate::builder::{FnBuilder, IrError, IrResult};
use inkwell::basic_block::BasicBlock;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, InstructionValue};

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

/// The three labels a [`NullGuard`] names: the null test, the guarded
/// block, and the join every path lands on.
///
/// A struct rather than three positionals because they are the same type
/// and one order is as plausible as another at a call site.
pub struct NullGuardLabels<'a> {
    /// Names the `ptr == null` comparison.
    pub test: &'a str,
    /// Names the block holding the guarded work.
    pub work: &'a str,
    /// Names the block both paths branch to.
    pub join: &'a str,
}

/// An open `if ptr != null { … }` region: the blocks are appended, the
/// test is emitted, and the builder is left inside the guarded block.
///
/// The shape exists because several releases must skip a null pointer
/// rather than pass it on — a teardown that first walks back to an
/// allocation header cannot be handed one, and the guard is what makes a
/// cleared slot a no-op instead of a fault. Owning it here rather than in
/// each release keeps the four blocks-and-branch lines from being
/// re-typed per site, where an inverted `cond_br` reads exactly like the
/// correct one.
#[must_use = "an open guard leaves the builder inside the guarded block; \
              close it to reach the join"]
pub struct NullGuard<'ctx> {
    join: BasicBlock<'ctx>,
    branch: InstructionValue<'ctx>,
}

impl<'ctx> NullGuard<'ctx> {
    /// Open the region on `ptr`, positioning the builder in the guarded
    /// block. The caller emits the work, then calls [`Self::close`].
    ///
    /// # Errors
    /// [`IrError::Shape`] when the builder sits in no function, or when
    /// the current block is already terminated.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        ptr: inkwell::values::PointerValue<'ctx>,
        labels: NullGuardLabels<'_>,
    ) -> IrResult<Self> {
        let function = fb.current_function()?;
        let work = fb.append_in(function, labels.work);
        let join = fb.append_in(function, labels.join);
        let is_null = fb.is_null(ptr, labels.test)?;
        let branch = fb.cond_br(is_null, join, work)?;
        fb.position(work);
        Ok(Self { join, branch })
    }

    /// The emitted branch, for a caller with a profile to attach.
    ///
    /// Handed back rather than annotated here, as [`FnBuilder::guard_index`]
    /// hands back its own: which side of a null test is hot is a judgement
    /// about the program, and this module has no view on it.
    pub fn branch(&self) -> InstructionValue<'ctx> {
        self.branch
    }

    /// Close the region: branch to the join and position there.
    ///
    /// A guarded body that terminated on its own (it returned, or threw)
    /// gets no branch — there is no edge left to add, and adding one
    /// would be a second terminator.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        if !fb.is_terminated() {
            fb.br(self.join)?;
        }
        fb.position(self.join);
        Ok(())
    }
}
