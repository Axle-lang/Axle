//! [`CondGuard`] — the one-armed region, and [`NullGuard`], that region with
//! its condition and its edge already chosen.
//!
//! [`super::CondBranch`] with no `otherwise` expresses the same thing
//! and appends an empty `else` block to do it. That block is correct IR and
//! LLVM removes it, but at `-O0` it is a block a reader of the dump has to
//! account for, so a site that has only one arm says so and gets two blocks
//! instead of three.

use super::{opening_block, seal_arm_at};
use crate::builder::{FnBuilder, IrResult};
use crate::diamond::Diamond;
use inkwell::basic_block::BasicBlock;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, InstructionValue, IntValue, PointerValue};

/// The two labels a one-armed guard gives the blocks it appends.
pub struct CondGuardLabels<'a> {
    /// Names the block holding the guarded work.
    pub work: &'a str,
    /// Names the block the skip edge goes to directly, and where the builder
    /// is left after the region is closed.
    pub join: &'a str,
}

/// Which edge of the condition runs the guarded work.
///
/// A named value rather than a positional `bool`: at a call site `true` says
/// only that somebody chose, and inverting a guard is the mistake that reads
/// exactly like the correct code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardedEdge {
    /// The work runs when the condition holds — every ordinary guard.
    WhenTrue,
    /// The work runs when it does not. A null test reads as "skip when null",
    /// so a guard built on one takes this edge; spelling it the other way
    /// would put an `xor` in the IR for a symmetry nobody reads.
    WhenFalse,
}

/// An open one-armed region `if cond { … }`: two blocks, one branch, and the
/// builder inside the guarded work.
///
/// [`super::CondBranch`] with no `otherwise` expresses the same thing and appends an
/// empty `else` block to do it. That block is correct IR and LLVM removes it,
/// but at `-O0` it is a block a reader of the dump has to account for, so a
/// site that has only one arm says so and gets two blocks instead of three.
///
/// [`NullGuard`] is this region with its condition and its edge already
/// chosen; the mechanism below is the only copy of it.
///
/// Dropping one without closing leaves the work block without a terminator —
/// invalid IR that `verify()` reports far from here, which is what the
/// `#[must_use]` is for.
#[must_use = "an open guard leaves the builder inside the guarded block; \
              close it to reach the join"]
pub struct CondGuard<'ctx> {
    /// The block holding the `cond_br`, and therefore the join's predecessor
    /// on the skip edge — the incoming block a φ needs for the skip value.
    ///
    /// Captured at open rather than asked of the caller: the skip edge has no
    /// block of its own, so its predecessor is whichever block the region
    /// opened from, and that is a fact only the region holds by then.
    entry: BasicBlock<'ctx>,
    join: BasicBlock<'ctx>,
    branch: InstructionValue<'ctx>,
}

impl<'ctx> CondGuard<'ctx> {
    /// Open the region on `cond`, positioning the builder in the work block.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::builder::IrError) when the builder sits in no
    /// function or in no block, or when the current block already has a
    /// terminator.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        cond: IntValue<'ctx>,
        edge: GuardedEdge,
        labels: CondGuardLabels<'_>,
    ) -> IrResult<Self> {
        let function = fb.current_function()?;
        let work = fb.append_in(function, labels.work);
        let join = fb.append_in(function, labels.join);
        let entry = opening_block(fb)?;
        let branch = match edge {
            GuardedEdge::WhenTrue => fb.cond_br(cond, work, join)?,
            GuardedEdge::WhenFalse => fb.cond_br(cond, join, work)?,
        };
        fb.position(work);
        Ok(Self {
            entry,
            join,
            branch,
        })
    }

    /// The emitted `cond_br`, for a caller with a branch-weight profile to
    /// attach. See [`super::CondBranch::branch`] for why it is handed back rather
    /// than annotated here.
    pub fn branch(&self) -> InstructionValue<'ctx> {
        self.branch
    }

    /// The join block — for a caller that needs to name it.
    pub fn join(&self) -> BasicBlock<'ctx> {
        self.join
    }

    /// Close a region that produces nothing: branch to the join and position
    /// there.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        self.seal_work(fb)?;
        fb.position(self.join);
        Ok(())
    }

    /// Close a region that answers a question: land at the join and return the
    /// φ joining `work_value` with the `skip_value` the untaken edge stands
    /// for.
    ///
    /// Neither incoming block comes from the caller. The work arm's is read
    /// from the builder — a body that emitted a guard of its own ends
    /// somewhere other than where it started, and naming its entry block is
    /// how a φ acquires an incoming that is not a predecessor. The skip arm's
    /// is the block the region opened from, since the skip edge has no block
    /// at all.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch, and
    /// [`IrError::Shape`](crate::builder::IrError) from [`Diamond::seal`].
    pub fn seal(
        self,
        fb: &FnBuilder<'ctx, '_>,
        ty: BasicTypeEnum<'ctx>,
        work_value: BasicValueEnum<'ctx>,
        skip_value: BasicValueEnum<'ctx>,
        phi_label: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        let work_exit = self.seal_work(fb)?;
        fb.position(self.join);
        Diamond::seal(
            fb,
            ty,
            (work_exit.map(|_| work_value), work_exit),
            (Some(skip_value), Some(self.entry)),
            phi_label,
        )
    }

    /// Branch the guarded body to the join and report the block it reached it
    /// from. [`super::seal_arm_at`] is the shared copy — this region and the
    /// two-armed one answer that question the same way or one of them is
    /// wrong.
    fn seal_work(&self, fb: &FnBuilder<'ctx, '_>) -> IrResult<Option<BasicBlock<'ctx>>> {
        seal_arm_at(fb, self.join)
    }
}

/// The three labels a [`NullGuard`] names: the null test, the guarded block,
/// and the join every path lands on.
///
/// A struct rather than three positionals because they are the same type and
/// one order is as plausible as another at a call site.
pub struct NullGuardLabels<'a> {
    /// Names the `ptr == null` comparison.
    pub test: &'a str,
    /// Names the block holding the guarded work.
    pub work: &'a str,
    /// Names the block both paths branch to.
    pub join: &'a str,
}

/// An open `if ptr != null { … }` region — [`CondGuard`] with its condition
/// and its edge already chosen.
///
/// The shape exists because several releases must skip a null pointer rather
/// than pass it on: a teardown that first walks back to an allocation header
/// cannot be handed one, and the guard is what makes a cleared slot a no-op
/// instead of a fault. Naming it separately keeps `is_null` from being spelled
/// at each site, where an inverted `cond_br` reads exactly like the correct
/// one.
///
/// It carries no mechanism of its own — [`Self::close`] and [`Self::seal`]
/// are [`CondGuard`]'s, so the increment's valueless region and the
/// decrement's value-producing one are the same code with the same φ rules.
#[must_use = "an open guard leaves the builder inside the guarded block; \
              close it to reach the join"]
pub struct NullGuard<'ctx>(CondGuard<'ctx>);

impl<'ctx> NullGuard<'ctx> {
    /// Open the region on `ptr`, positioning the builder in the guarded block.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::builder::IrError) when the builder sits in no
    /// function or in no block, or when the current block is already
    /// terminated.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        ptr: PointerValue<'ctx>,
        labels: NullGuardLabels<'_>,
    ) -> IrResult<Self> {
        let is_null = fb.is_null(ptr, labels.test)?;
        Ok(Self(CondGuard::open(
            fb,
            is_null,
            GuardedEdge::WhenFalse,
            CondGuardLabels {
                work: labels.work,
                join: labels.join,
            },
        )?))
    }

    /// The emitted branch, for a caller with a profile to attach.
    ///
    /// Handed back rather than annotated here, as [`FnBuilder::guard_index`]
    /// hands back its own: which side of a null test is hot is a judgement
    /// about the program, and this module has no view on it.
    pub fn branch(&self) -> InstructionValue<'ctx> {
        self.0.branch()
    }

    /// Close the region: branch to the join and position there.
    ///
    /// A guarded body that terminated on its own (it returned, or threw) gets
    /// no branch — there is no edge left to add, and adding one would be a
    /// second terminator.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        self.0.close(fb)
    }

    /// Close a region that answers a question: the φ of the guarded answer and
    /// the `null_value` the skipped path stands for. See [`CondGuard::seal`]
    /// for where the two incoming blocks come from.
    ///
    /// # Errors
    /// Propagates [`CondGuard::seal`]'s.
    pub fn seal(
        self,
        fb: &FnBuilder<'ctx, '_>,
        ty: BasicTypeEnum<'ctx>,
        work_value: BasicValueEnum<'ctx>,
        null_value: BasicValueEnum<'ctx>,
        phi_label: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        self.0.seal(fb, ty, work_value, null_value, phi_label)
    }
}
