//! [`CondBranch`] — the two-way region, in its two states.
//!
//! The region is two types because it has two states, and the second is
//! reachable only through the first: [`CondBranch::open`] leaves the builder in
//! the `then` arm, [`CondBranch::otherwise`] consumes it and hands back a
//! [`CondBranchElse`] with the builder in the other arm, and only that one
//! closes. A caller cannot seal a region whose first arm it never sealed,
//! because there is no value of the right type to call `seal` on.
//!
//! The join value is what this adds over the one-armed forms in
//! [`super::guard`]: a two-way branch is the shape a back end reaches for when
//! it wants one answer computed two ways.

use crate::builder::{FnBuilder, IrError, IrResult};
use crate::diamond::{BranchOutcome, Diamond};
use inkwell::basic_block::BasicBlock;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, InstructionValue, IntValue};

/// One arm produced a value and the other did not, so the φ would have one
/// incoming and the join two predecessors.
const ARMS_DISAGREE: &str = "CondBranchElse::seal: the `then` arm produced no value";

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
    /// Names the block both arms reach, and where the builder is left once the
    /// region closes.
    pub join: &'a str,
}

/// An open two-way region with the builder in its `then` arm.
///
/// Dropping one leaves both arms without a terminator and the join
/// unreachable — invalid IR that `verify()` reports far from here, which is
/// what the `#[must_use]` is for.
#[must_use = "an open branch leaves the builder inside the `then` arm; call \
              `otherwise` to reach the other one"]
pub struct CondBranch<'ctx> {
    /// Where the builder goes when the `then` arm is sealed.
    els: BasicBlock<'ctx>,
    /// Where both arms branch, and where the builder ends up.
    join: BasicBlock<'ctx>,
    /// The emitted `cond_br`, for a caller with a profile to attach.
    branch: InstructionValue<'ctx>,
}

/// The same region past its `then` arm, with the builder in the `else` one.
///
/// It carries the `then` arm's outcome — the value it produced and the block it
/// reached the join from — because that pair is what the φ is keyed on and it
/// stops being observable the moment the builder leaves.
#[must_use = "the `else` arm has no terminator until the region is closed"]
pub struct CondBranchElse<'ctx> {
    join: BasicBlock<'ctx>,
    then: BranchOutcome<'ctx>,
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
        Ok(Self { els, join, branch })
    }

    /// The emitted `cond_br`, for a caller with a branch-weight profile to
    /// attach.
    ///
    /// Handed back rather than annotated here: which side of a condition is
    /// hot is a fact about the program, and the kernel has none.
    pub fn branch(&self) -> InstructionValue<'ctx> {
        self.branch
    }

    /// Seal the `then` arm with the value it produced and move to the `else`
    /// arm.
    ///
    /// `value` is `None` when the arm produces nothing, which pairs with
    /// [`CondBranchElse::close`]; a region that answers a question passes one
    /// here and closes with [`CondBranchElse::seal`]. It is taken here rather
    /// than at the close because this is where the value is live: past this
    /// call the builder is in the other arm and the `then` block is behind it.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch to the join.
    pub fn otherwise(
        self,
        fb: &FnBuilder<'ctx, '_>,
        value: Option<BasicValueEnum<'ctx>>,
    ) -> IrResult<CondBranchElse<'ctx>> {
        let then = fb.branch_to_with(self.join, value)?;
        fb.position(self.els);
        Ok(CondBranchElse {
            join: self.join,
            then,
        })
    }
}

impl<'ctx> CondBranchElse<'ctx> {
    /// Close a region that produces no value: both arms reach the join and the
    /// builder is left there.
    ///
    /// # Errors
    /// Propagates an inkwell builder error from the branch.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        fb.branch_to(self.join)?;
        fb.position(self.join);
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
    /// [`IrError::Shape`](crate::builder::IrError) when the `then` arm reached
    /// the join without a value — the φ would then have one incoming and the
    /// join two predecessors, which `verify()` rejects far from here. Also
    /// propagates an inkwell builder error from the branch, and
    /// [`Diamond::seal`]'s own refusal.
    pub fn seal(
        self,
        fb: &FnBuilder<'ctx, '_>,
        ty: BasicTypeEnum<'ctx>,
        else_value: BasicValueEnum<'ctx>,
        phi_label: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        if let (None, Some(_)) = self.then {
            return Err(IrError::shape(ARMS_DISAGREE));
        }
        let els = fb.branch_to_with(self.join, Some(else_value))?;
        fb.position(self.join);
        Diamond::seal(fb, ty, self.then, els, phi_label)
    }
}
