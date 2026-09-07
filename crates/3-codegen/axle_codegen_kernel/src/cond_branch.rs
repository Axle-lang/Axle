//! The two-way branch on a condition: [`CondBranch`] when both arms are
//! written, [`CondGuard`] when only one is.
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
//! [`NullGuard::branch`](crate::diamond::NullGuard::branch) does.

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

    /// Branch the block the builder currently sits in to the join, and report
    /// what that arm contributes to the φ.
    ///
    /// The exit block is read from the builder, never taken from the caller:
    /// an arm that opened control flow of its own ends somewhere other than
    /// where it started, and that last block is the join's predecessor. An arm
    /// that terminated itself reaches the join through no block, so it
    /// contributes `(None, None)` — [`Diamond::seal`]'s spelling for a dead
    /// branch — rather than a value with nowhere to come from.
    fn seal_arm(
        &self,
        fb: &FnBuilder<'ctx, '_>,
        value: Option<BasicValueEnum<'ctx>>,
    ) -> IrResult<BranchOutcome<'ctx>> {
        if fb.is_terminated() {
            return Ok((None, None));
        }
        let exit = fb.insert_block();
        fb.br(self.join)?;
        Ok((value, exit))
    }
}

/// The two labels a [`CondGuard`] gives the blocks it appends.
pub struct CondGuardLabels<'a> {
    /// Names the block entered when the condition holds.
    pub work: &'a str,
    /// Names the block the false edge goes to directly, and where the builder
    /// is left after [`CondGuard::close`].
    pub join: &'a str,
}

/// An open `if cond { … }` region on an arbitrary condition: two blocks, one
/// branch, and the builder inside the guarded work.
///
/// [`CondBranch`] with no `otherwise` expresses the same thing and appends an
/// empty `else` block to do it. That block is correct IR and LLVM removes it,
/// but at `-O0` it is a block a reader of the dump has to account for, so a
/// site that has only one arm says so and gets two blocks instead of three.
///
/// [`NullGuard`](crate::diamond::NullGuard) is the null-shaped sibling and
/// keeps the opposite polarity deliberately: a null test reads as "skip when
/// null", so its work runs on the *false* edge. This one runs its work when
/// the condition holds, which is how every other guard in a back end is
/// spelled.
///
/// Dropping one without closing leaves the work block without a terminator —
/// invalid IR that `verify()` reports far from here, which is what the
/// `#[must_use]` is for.
#[must_use = "an open guard leaves the builder inside the guarded block; \
              close it to reach the join"]
pub struct CondGuard<'ctx> {
    join: BasicBlock<'ctx>,
    branch: InstructionValue<'ctx>,
}

impl<'ctx> CondGuard<'ctx> {
    /// Open the region on `cond`, positioning the builder in the work block.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::builder::IrError) when the builder sits in no
    /// function, or when the current block already has a terminator.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        cond: IntValue<'ctx>,
        labels: CondGuardLabels<'_>,
    ) -> IrResult<Self> {
        let function = fb.current_function()?;
        let work = fb.append_in(function, labels.work);
        let join = fb.append_in(function, labels.join);
        let branch = fb.cond_br(cond, work, join)?;
        fb.position(work);
        Ok(Self { join, branch })
    }

    /// The emitted `cond_br`, for a caller with a branch-weight profile to
    /// attach. See [`CondBranch::branch`] for why it is handed back rather
    /// than annotated here.
    pub fn branch(&self) -> InstructionValue<'ctx> {
        self.branch
    }

    /// The join block — for a caller that needs to name it.
    pub fn join(&self) -> BasicBlock<'ctx> {
        self.join
    }

    /// Close the region: branch to the join and position there.
    ///
    /// A body that terminated on its own gets no branch — there is no edge
    /// left to add, and adding one would be a second terminator. The exit
    /// block is the builder's own, so a body that opened control flow of its
    /// own is branched from where it ends.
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
