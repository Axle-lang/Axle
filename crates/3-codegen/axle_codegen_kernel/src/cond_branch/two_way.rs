//! [`CondBranch`] — the two-way region, both arms written.
//!
//! The join value is what this adds over the one-armed forms in
//! [`super::guard`]: a two-way branch is the shape a back end reaches for when
//! it wants one answer computed two ways.

use super::seal_arm_at;
use crate::builder::{FnBuilder, IrResult};
use crate::diamond::{BranchOutcome, Diamond};
use inkwell::basic_block::BasicBlock;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, InstructionValue, IntValue};

/// The three labels a [`CondBranch`] gives the blocks it appends.
///
/// A struct rather than three positionals of one type: at a call site nothing
/// would catch a transposed pair, and the three names land in the IR a reader
/// is looking at.
pub struct CondBranchLabels<'a> {
    /// Names the block entered when the condition holds.
    pub then: &'a str,
    /// Names the block entered when it does not.
    pub els: &'a str,
    /// Names the block both arms reach, and where the builder is left after
    /// [`CondBranch::close`] or [`CondBranch::seal`].
    pub join: &'a str,
}

/// An open two-way region: the three blocks exist, the `cond_br` is emitted,
/// and the builder sits in the `then` arm.
///
/// Dropping one without closing leaves both arms without a terminator and the
/// join unreachable — invalid IR that `verify()` reports far from here, which
/// is what the `#[must_use]` is for.
#[must_use = "an open branch leaves the builder inside the `then` arm; close \
              it so both arms reach the join and the builder reaches it too"]
pub struct CondBranch<'ctx> {
    /// Where the builder goes when the `then` arm is sealed.
    els: BasicBlock<'ctx>,
    /// Where both arms branch, and where the builder ends up.
    join: BasicBlock<'ctx>,
    /// The emitted `cond_br`, for a caller with a profile to attach.
    branch: InstructionValue<'ctx>,
    /// The `then` arm's value and exit block once sealed; `None` while the
    /// builder is still inside that arm.
    then_outcome: Option<BranchOutcome<'ctx>>,
}

impl<'ctx> CondBranch<'ctx> {
    /// Open the region on `cond`, appending the three blocks and positioning
    /// the builder in the `then` arm.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::builder::IrError) when the builder sits in no
    /// function, or when the current block already has a terminator.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        cond: IntValue<'ctx>,
        labels: CondBranchLabels<'_>,
    ) -> IrResult<Self> {
        let function = fb.current_function()?;
        let then = fb.append_in(function, labels.then);
        let els = fb.append_in(function, labels.els);
        let join = fb.append_in(function, labels.join);
        let branch = fb.cond_br(cond, then, els)?;
        fb.position(then);
        Ok(Self {
            els,
            join,
            branch,
            then_outcome: None,
        })
    }

    /// The emitted `cond_br`, for a caller with a branch-weight profile to
    /// attach.
    ///
    /// Handed back rather than annotated here: which side of a condition is
    /// hot is a fact about the program, and the kernel has none.
    pub fn branch(&self) -> InstructionValue<'ctx> {
        self.branch
    }

    /// The join block — for a caller that needs to name it, typically to jump
    /// there early from inside an arm.
    pub fn join(&self) -> BasicBlock<'ctx> {
        self.join
    }

    /// Seal the `then` arm with the value it produced and move to the `else`
    /// arm.
    ///
    /// `value` is `None` when the arm produces nothing — a valueless region,
    /// or an arm whose only job is a side effect. It is taken here rather than
    /// at [`Self::seal`] because this is where the value is live: past this
    /// call the builder is in the other arm and the `then` block is behind it.
    ///
    /// Calling it is optional. A region closed without it is the one-armed
    /// guard `if cond { … }`: the `else` block stays empty and falls through
    /// to the join. A site that knows it has one arm should say so with
    /// [`CondGuard`] instead and get two blocks rather than three.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch to the join.
    pub fn otherwise(
        &mut self,
        fb: &FnBuilder<'ctx, '_>,
        value: Option<BasicValueEnum<'ctx>>,
    ) -> IrResult<()> {
        self.seal_then(fb, value)?;
        fb.position(self.els);
        Ok(())
    }

    /// Close a region that produces no value: both arms reach the join and the
    /// builder is left there.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from either branch.
    pub fn close(mut self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        self.finish(fb, None)?;
        Ok(())
    }

    /// Close a region that produces a value: seal the `else` arm with
    /// `else_value`, land at the join and return the φ of type `ty`.
    ///
    /// The φ itself is [`Diamond::seal`]'s, which owns the live-shape cases —
    /// two live arms, one, or neither. What this adds is the pair of exit
    /// blocks that φ is keyed on, taken from the builder rather than from the
    /// caller.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from either branch, and
    /// [`IrError::Shape`](crate::builder::IrError) from [`Diamond::seal`] when
    /// an arm claims a value with no live exit.
    pub fn seal(
        mut self,
        fb: &FnBuilder<'ctx, '_>,
        ty: BasicTypeEnum<'ctx>,
        else_value: BasicValueEnum<'ctx>,
        phi_label: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        let (then, els) = self.finish(fb, Some(else_value))?;
        Diamond::seal(fb, ty, then, els, phi_label)
    }

    /// Seal both arms and land at the join, answering with each arm's outcome.
    ///
    /// Shared by [`Self::close`] and [`Self::seal`] so the two orders — seal
    /// `then` if the caller never did, seal `else`, position the join — cannot
    /// diverge between the valueless and the value-producing path.
    fn finish(
        &mut self,
        fb: &FnBuilder<'ctx, '_>,
        else_value: Option<BasicValueEnum<'ctx>>,
    ) -> IrResult<(BranchOutcome<'ctx>, BranchOutcome<'ctx>)> {
        // No `otherwise` means the caller wrote a one-armed guard: the builder
        // is still in `then`, and `else` is the empty block it never entered.
        if self.then_outcome.is_none() {
            self.otherwise(fb, None)?;
        }
        let els = self.seal_arm(fb, else_value)?;
        fb.position(self.join);
        let then = self.then_outcome.unwrap_or((None, None));
        Ok((then, els))
    }

    /// Record the `then` arm's outcome. Separate from [`Self::seal_arm`] only
    /// to keep the field write in one place.
    fn seal_then(
        &mut self,
        fb: &FnBuilder<'ctx, '_>,
        value: Option<BasicValueEnum<'ctx>>,
    ) -> IrResult<()> {
        self.then_outcome = Some(self.seal_arm(fb, value)?);
        Ok(())
    }

    /// What the arm the builder sits in contributes to the φ.
    ///
    /// [`super::seal_arm_at`] owns the branch and the exit block; this only
    /// pairs the value with it, and drops the value when the arm turned out to
    /// be dead — `(None, None)` is [`Diamond::seal`]'s spelling for a branch
    /// with nowhere to come from.
    fn seal_arm(
        &self,
        fb: &FnBuilder<'ctx, '_>,
        value: Option<BasicValueEnum<'ctx>>,
    ) -> IrResult<BranchOutcome<'ctx>> {
        let exit = seal_arm_at(fb, self.join)?;
        Ok((exit.and(value), exit))
    }
}
