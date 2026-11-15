//! [`FastPath`] — a hot path with preconditions, and one fallback for all of
//! them.
//!
//! At one precondition this is [`CondBranch`](crate::regions::CondBranch). Past one it
//! is not: the second test lives *inside* the then-arm, after work the first
//! made safe, and its false edge has to reach the region's `else` block — which
//! a two-way region hands out only through `otherwise`, because an arm
//! branching into its sibling is how a join gets a predecessor nobody planned
//! for. So the fallback is named once, at the open, and every test routes to it
//! by construction.
//!
//! Entry: a positioned builder, in the block computing the first condition.
//! Exit: the builder at the join, with the φ of both paths — or at the join
//! with no φ, for a path that produces nothing.

use crate::builder::{Cond, FnBuilder, Instruction, IrError, IrResult, Value};
use crate::cond_branch::CondBranchElse;
use crate::ir::Block;

/// The refusal of a precondition on a block that already ends: reported before the pass block
/// is appended, so a refused precondition leaves the function as it found it.
const REQUIRE_ON_TERMINATED_BLOCK: &str = "a fast-path precondition on an already-terminated block";

/// The hot path ended in no block, so there is nothing to sink the fallback
/// behind. Unreachable through the region — `open` needs a positioned builder
/// and `require` leaves one — and refused rather than silently skipped, so a
/// path that does reach it names itself.
const NO_HOT_BLOCK: &str = "FastPath::otherwise: the hot path ended in no block";

/// LLVM refused to sink the fallback behind the hot path, which it does only
/// for blocks belonging to different functions.
const REORDER_REFUSED: &str = "FastPath::otherwise: the fallback and the hot path are not siblings";

/// The two blocks a [`FastPath`] appends at its open.
///
/// The per-test blocks are named at each [`FastPath::require`] instead: they
/// are the caller's steps, and only the caller knows what each one does.
pub struct FastPathLabels<'a> {
    /// Reached by every failed precondition.
    pub fallback: &'a str,
    /// Reached by both paths, and where the builder is left at the seal.
    pub join: &'a str,
}

/// An open fast path: the fallback and join exist, and the builder sits in
/// the block computing the next precondition.
#[must_use = "an open fast path leaves the builder on the hot side; call \
              `otherwise` to reach the fallback"]
pub struct FastPath<'ctx> {
    fallback: Block<'ctx>,
    join: Block<'ctx>,
}

impl<'ctx> FastPath<'ctx> {
    /// Append the fallback and the join, leaving the builder where it is —
    /// the first precondition has not been computed yet.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the builder sits in no function.
    pub fn open(fb: &FnBuilder<'ctx, '_>, labels: FastPathLabels<'_>) -> IrResult<Self> {
        let function = fb.current_function()?;
        Ok(Self {
            fallback: fb.append_in(function, labels.fallback),
            join: fb.append_in(function, labels.join),
        })
    }

    /// `cond` must hold to stay on the fast path; every other outcome reaches
    /// the fallback.
    ///
    /// Appends `next` — the block the path continues in — and positions the
    /// builder there, so the work this test makes safe is written after the
    /// call rather than guarded by hand. Answers the branch, for a caller with
    /// a weight profile to attach.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the builder sits in no function or the current
    /// block already has a terminator.
    pub fn require(
        &self,
        fb: &FnBuilder<'ctx, '_>,
        cond: Cond<'ctx>,
        next: &str,
    ) -> IrResult<Instruction<'ctx>> {
        fb.require_open_block_for(REQUIRE_ON_TERMINATED_BLOCK)?;
        let function = fb.current_function()?;
        let on_pass = fb.append_in(function, next);
        let branch = fb.cond_br(cond, on_pass, self.fallback)?;
        fb.position(on_pass);
        Ok(branch)
    }

    /// The fast path is done and produced `value`; branch to the join, sink
    /// the fallback and the join behind the hot blocks, and move to the
    /// fallback.
    ///
    /// `None` is a path that answers nothing, and pairs with
    /// [`CondBranchElse::close`]. A value passed for a block that already
    /// terminated is discarded rather than stored — the same reading
    /// [`crate::regions::CondBranch::otherwise`] applies.
    ///
    /// The answer is [`CondBranchElse`]: past the hot arm nothing is left that
    /// is specific to a fast path.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the hot path ended in no block, or when LLVM
    /// refuses the re-ordering because the blocks no longer share a function.
    pub fn otherwise(
        self,
        fb: &FnBuilder<'ctx, '_>,
        value: Option<Value<'ctx>>,
    ) -> IrResult<CondBranchElse<'ctx>> {
        let last_hot = fb
            .insert_block()
            .ok_or_else(|| IrError::shape(NO_HOT_BLOCK))?;
        let fast = fb.branch_to_with(self.join, value)?;
        self.fallback
            .move_after(last_hot)
            .and_then(|()| self.join.move_after(self.fallback))
            .map_err(|()| IrError::shape(REORDER_REFUSED))?;
        fb.position(self.fallback);
        Ok(CondBranchElse::past_first_arm(self.join, fast))
    }
}
