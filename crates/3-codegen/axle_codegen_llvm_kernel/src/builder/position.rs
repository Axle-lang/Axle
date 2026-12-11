//! Emitting somewhere else in the function without disturbing where the
//! caller stands.
//!
//! Several kernel and back-end operations must place an instruction at a
//! point other than the current one: an `alloca` belongs in the entry block
//! whatever block the caller is lowering, a `llvm.lifetime.start` belongs
//! immediately after its `alloca`, a null-init store belongs there too.
//!
//! The obvious shape — save, move, emit, move back — cannot be written
//! correctly against this API. LLVM's insertion point is an *iterator into a
//! block*, and the only reader inkwell exposes is `get_insert_block`, which
//! yields the block and loses the position within it. A helper that saves
//! `get_insert_block()` and restores with `position_at_end` therefore does
//! not restore the caller's insertion point: it silently promotes a
//! mid-block position to the end of that block, and everything the caller
//! emits afterwards lands in the wrong place — sometimes a use-before-def
//! `verify()` catches, sometimes a plain wrong order it does not.
//!
//! So nothing here saves and restores. Each scope runs the excursion on its
//! **own** builder, positioned where the excursion belongs; the caller's
//! builder is never moved, so there is nothing to restore and no position to
//! lose. Exactness is structural rather than best-effort. The scratch
//! builder costs one small LLVM allocation per excursion, against an
//! excursion that emits at least one instruction — not a trade worth
//! avoiding.
//!
//! [`FnBuilder::position_before`] stays crate-private for the same reason:
//! it is the one operation that can leave a builder mid-block, and a
//! back-end holding it can re-create by hand exactly the trap the scopes
//! exist to remove.

use inkwell::builder::Builder;

use super::sealed::Wraps;
use super::{Block, FnBuilder, Insertion, Instruction, IrError, IrResult};

/// An instruction that is not attached to a basic block has no "after" to
/// position at.
const ORPHAN_INSTRUCTION: &str =
    "with_position_after: the instruction is not attached to a basic block";

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Position the builder immediately before `instruction`.
    ///
    /// Test-only, and that is the whole point: this is the one operation that
    /// leaves a builder mid-block, and no `get_insert_position` exists to undo
    /// it. Production moves a builder only through the scopes below, which run
    /// on a detached builder and never touch the caller's. What remains here is
    /// the way a test *creates* the mid-block position those scopes must
    /// survive.
    #[cfg(test)]
    pub(crate) fn position_before(&self, instruction: Instruction<'ctx>) {
        self.builder.position_before(&instruction.llvm());
        self.note_insertion(Insertion::Interior);
    }

    /// Run `f` with a builder positioned immediately **before**
    /// `instruction`. This builder's own insertion point is untouched.
    ///
    /// # Errors
    /// Whatever `f` returns.
    pub fn with_position_before<T, F>(&self, instruction: Instruction<'ctx>, f: F) -> IrResult<T>
    where
        F: for<'s> FnOnce(FnBuilder<'ctx, 's>) -> IrResult<T>,
    {
        self.detached(
            Insertion::Interior,
            |b| b.position_before(&instruction.llvm()),
            f,
        )
    }

    /// Run `f` with a builder positioned immediately **after**
    /// `instruction`. This builder's own insertion point is untouched.
    ///
    /// "After" has two spellings, because LLVM only ever inserts *before* a
    /// point: before the next instruction when there is one, at the end of
    /// the parent block when `instruction` is currently last. Positioning
    /// with `instruction` itself would put the emission *before* it — for an
    /// `alloca` and its `lifetime.start` that is a
    /// "does not dominate all uses" the verifier rejects.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when `instruction` is not attached to a block;
    /// otherwise whatever `f` returns.
    pub fn with_position_after<T, F>(&self, instruction: Instruction<'ctx>, f: F) -> IrResult<T>
    where
        F: for<'s> FnOnce(FnBuilder<'ctx, 's>) -> IrResult<T>,
    {
        // The parent is read first on purpose: LLVM's "next instruction"
        // query walks the parent block's list and has no defined answer for
        // an instruction that is not in one.
        let parent = instruction
            .block()
            .ok_or_else(|| IrError::shape(ORPHAN_INSTRUCTION))?;
        match instruction.next() {
            Some(next) => {
                self.detached(Insertion::Interior, |b| b.position_before(&next.llvm()), f)
            }
            None => self.detached(Insertion::AtEnd, |b| b.position_at_end(parent.llvm()), f),
        }
    }

    /// Run `f` with a builder positioned at the **top** of `block` — before
    /// its first instruction, or at its end when it is still empty.
    ///
    /// The entry-block placement [`Self::alloca_in_entry`] needs: an alloca
    /// hoisted above the entry's existing code is in the entry block on
    /// every path, whereas one appended after a branch is not in the entry
    /// block at all.
    ///
    /// # Errors
    /// Whatever `f` returns.
    pub(crate) fn with_position_at_top_of<T, F>(&self, block: Block<'ctx>, f: F) -> IrResult<T>
    where
        F: for<'s> FnOnce(FnBuilder<'ctx, 's>) -> IrResult<T>,
    {
        match block.first_instruction() {
            Some(first) => {
                self.detached(Insertion::Interior, |b| b.position_before(&first.llvm()), f)
            }
            None => self.detached(Insertion::AtEnd, |b| b.position_at_end(block.llvm()), f),
        }
    }

    /// The mechanism the three scopes share: a scratch builder over the same
    /// context, placed by `place`, handed to `f` as a full [`FnBuilder`], and
    /// dropped at the end of the scope. `self` is only the source of the
    /// context — its insertion point is neither read nor written.
    ///
    /// `placement` is where `place` lands, not a property of being detached:
    /// two of these scopes land at a block's end, where a terminator is as much
    /// in the way as it is on the undetached path.
    fn detached<T, P, F>(&self, placement: Insertion, place: P, f: F) -> IrResult<T>
    where
        P: for<'b> FnOnce(&'b Builder<'ctx>),
        F: for<'s> FnOnce(FnBuilder<'ctx, 's>) -> IrResult<T>,
    {
        let scratch = self.ctx.create_builder();
        place(&scratch);
        f(FnBuilder::placed(self.ctx, &scratch, placement))
    }
}
