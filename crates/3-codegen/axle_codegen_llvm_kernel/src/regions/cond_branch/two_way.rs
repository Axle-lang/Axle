//! [`CondBranch`] — the two-way region, in its two states.
//!
//! Two types because there are two states, and the second is reachable only
//! through the first: a caller cannot close a region whose `then` arm it never
//! sealed, because there is no value of the right type to call `close` on.

use crate::builder::{Cond, FnBuilder, Instruction, IrResult, Repr, Value};
use crate::ir::Block;
use crate::regions::diamond::{BranchOutcome, Diamond};

/// The refusal of an open on a block that already ends: reported before any block of the
/// region is appended, so a refused open leaves the function as it found it.
const OPEN_ON_TERMINATED_BLOCK: &str = "a conditional branch opened on an already-terminated block";

/// The three blocks a [`CondBranch`] appends, named.
///
/// A struct rather than three positionals of one type: nothing at a call site
/// would catch a transposed pair.
pub struct CondBranchLabels<'a> {
    /// Entered when the condition holds.
    pub then: &'a str,
    /// Entered when it does not.
    pub els: &'a str,
    /// Reached by both arms, and where the builder is left at the close.
    pub join: &'a str,
}

/// An open two-way region, builder in the `then` arm.
///
/// Dropping one leaves both arms without a terminator and the join
/// unreachable — what the `#[must_use]` is for.
#[must_use = "an open branch leaves the builder inside the `then` arm; call \
              `otherwise` to reach the other one"]
pub struct CondBranch<'ctx> {
    els: Block<'ctx>,
    join: Block<'ctx>,
    branch: Instruction<'ctx>,
}

/// A two-sided region past its first arm, builder in the second one.
///
/// It carries the first arm's outcome because that is what the φ is keyed on.
/// Shared by [`CondBranch`] and [`FastPath`](crate::regions::FastPath): the two
/// differ only on the open side.
#[must_use = "the second arm has no terminator until the region is closed"]
pub struct CondBranchElse<'ctx> {
    join: Block<'ctx>,
    then: BranchOutcome<'ctx>,
}

impl<'ctx> CondBranchElse<'ctx> {
    /// The state a region reaches when its first arm is sealed. `pub(crate)`
    /// because only a region opens one.
    pub(crate) fn past_first_arm(join: Block<'ctx>, then: BranchOutcome<'ctx>) -> Self {
        Self { join, then }
    }
}

impl<'ctx> CondBranch<'ctx> {
    /// Open on `cond`: append the three blocks, emit the `cond_br`, position
    /// the builder in the `then` arm.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the builder sits
    /// in no function, or when the current block already has a terminator.
    pub fn open(
        fb: &FnBuilder<'ctx, '_>,
        cond: Cond<'ctx>,
        labels: CondBranchLabels<'_>,
    ) -> IrResult<Self> {
        fb.require_open_block(OPEN_ON_TERMINATED_BLOCK)?;
        let function = fb.current_function()?;
        let then = fb.append_in(function, labels.then);
        let els = fb.append_in(function, labels.els);
        let join = fb.append_in(function, labels.join);
        let branch = fb.cond_br(cond, then, els)?;
        fb.position(then);
        Ok(Self { els, join, branch })
    }

    /// The emitted `cond_br`, for a caller with a branch-weight profile to
    /// attach. Which side is hot is a fact about the program, and the kernel
    /// has none.
    pub fn branch(&self) -> Instruction<'ctx> {
        self.branch
    }

    /// Seal the `then` arm with the value it produced and move to the `else`
    /// arm.
    ///
    /// The value is taken here because this is where it is live. `None` pairs
    /// with [`CondBranchElse::close`]; a region answering a question passes one
    /// and closes with [`CondBranchElse::seal`].
    pub fn otherwise(
        self,
        fb: &FnBuilder<'ctx, '_>,
        value: Option<Value<'ctx>>,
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
    /// Close a region that produces no value, leaving the builder at the join.
    pub fn close(self, fb: &FnBuilder<'ctx, '_>) -> IrResult<()> {
        fb.branch_to(self.join)?;
        fb.position(self.join);
        Ok(())
    }

    /// Close a region that produces a value: seal the `else` arm, land at the
    /// join, return the φ of type `ty`.
    ///
    /// `else_value` is an `Option` for the same reason
    /// [`CondBranch::otherwise`]'s is: an arm whose body ended in a `return`,
    /// a `throw` or a `break` reaches no join and contributes no incoming, and
    /// a caller holding no value for it must be able to say so rather than
    /// invent one. A value passed for an arm that did terminate is discarded,
    /// not stored.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the `then` arm
    /// reached the join with no value — the φ would have one incoming against
    /// two predecessors, which `verify()` rejects far from the arm that
    /// skipped it. Otherwise propagates the branch's error and
    /// `Diamond::seal`'s.
    pub fn seal(
        self,
        fb: &FnBuilder<'ctx, '_>,
        ty: Repr<'ctx>,
        else_value: Option<Value<'ctx>>,
        phi_label: &str,
    ) -> IrResult<Value<'ctx>> {
        let els = fb.branch_to_with(self.join, else_value)?;
        fb.position(self.join);
        Diamond::seal(fb, ty, self.then, els, phi_label)
    }
}
