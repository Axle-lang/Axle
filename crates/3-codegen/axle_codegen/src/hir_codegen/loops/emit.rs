//! The phases a `while` / `do-while` / `for` is emitted in.
//!
//! Split from [`super`], which holds the builder's surface and the shape
//! enum: this is what that surface runs. Each phase answers one question —
//! which blocks exist, what the header tests, what an iteration owes at its
//! end, and which branch LLVM should hang `!llvm.loop` off.
//!
//! Entry: the builder positioned in the preheader, the loop's payload already
//! destructured. Exit: the builder at the loop's exit block, every block
//! terminated.

use alloc::{arena_finalizer, arena_inline};

use axle_hir::{HirBlock, HirExpr, HirTripCount};

use axle_codegen_kernel::ir::{Block, Instruction};

use super::{labels_for, LoopShape};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::dispatch_stmt::lower_block;
use crate::hir_codegen::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::hir_codegen::{alloc, ProgramCodegen};
use crate::labels;

/// The blocks a loop runs through.
pub(super) struct LoopBlocks<'ctx> {
    /// Holds the condition — which for a `do-while` is the *post*-body test,
    /// emitted there so the body can `continue` to it.
    pub(super) header: Block<'ctx>,
    /// Holds one iteration's statements, and the latch that ends it.
    pub(super) body: Block<'ctx>,
    /// A `for`'s dedicated update block, when it has an update expression.
    pub(super) update: Option<Block<'ctx>>,
    /// Where the loop leaves — the builder's position once the shape is
    /// closed, and what `break` branches to.
    pub(super) exit: Block<'ctx>,
}

impl<'ctx> LoopBlocks<'ctx> {
    /// Append every block the shape needs, before any of them is filled.
    ///
    /// All at once because the branches cross: the header tests into the body
    /// and out to the exit, and a `for`'s latch goes to the update rather than
    /// back to the header. A block appended when its predecessor wants it puts
    /// them in emission order instead of source order, which reads as a
    /// different loop in the dumped IR for no difference in behaviour.
    ///
    /// `update` exists only where there is something to put in it — a `for`
    /// with an update expression. An empty one would cost a branch the latch
    /// has to take and `simplifycfg` has to remove.
    ///
    /// # Errors
    /// [`CodegenError::Internal`] when there is no enclosing function to append
    /// to, which is a detached builder and not a shape a program can produce.
    pub(super) fn open(
        cg: &ProgramCodegen<'ctx, '_>,
        shape: LoopShape,
        has_update: bool,
    ) -> Result<Self, CodegenError> {
        let function = cg.current_function()?;
        let (header_label, body_label, exit_label) = labels_for(shape);
        Ok(Self {
            header: cg.ir().append_in(function, header_label),
            body: cg.ir().append_in(function, body_label),
            update: (matches!(shape, LoopShape::For) && has_update)
                .then(|| cg.ir().append_in(function, labels::LL_FOR_UPDATE)),
            exit: cg.ir().append_in(function, exit_label),
        })
    }

    /// Where a `continue` lands: a `for`'s update block when it has one, and
    /// otherwise the header — which for a `do-while` is its post-body test.
    fn continue_target(&self, shape: LoopShape) -> Block<'ctx> {
        match shape {
            LoopShape::While | LoopShape::DoWhile => self.header,
            LoopShape::For => self.update.unwrap_or(self.header),
        }
    }
}

/// Whether each iteration brackets its own arena scope.
pub(super) struct IterationScope {
    pub(super) arena_per_iteration: bool,
    pub(super) arena_finalizers_per_iteration: bool,
}

/// Emit the header's test and the branch it drives.
///
/// One emission for all three shapes; what differs is only where the
/// condition comes from. A `while` or `for` may have none — an infinite loop
/// falls through to the body — whereas a `do-while`'s header *is* its
/// post-body test, so a missing one is a lowering breach rather than an
/// infinite loop.
pub(super) fn emit_condition<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: LoopShape,
    condition: Option<&HirExpr>,
    blocks: &LoopBlocks<'ctx>,
    trip_count: HirTripCount,
) -> Result<(), CodegenError> {
    cg.ir().position(blocks.header);
    let cond = match (shape, condition) {
        (_, Some(c)) => cg.lower_cond(c)?,
        (LoopShape::DoWhile, None) => return Err(internal_err(msg::DO_WHILE_NO_CONDITION)),
        (_, None) => cg.const_bool(true),
    };

    let br = cg.ir().cond_br(cond, blocks.body, blocks.exit)?;
    branch_weights::attach(cg.md(), br, BranchProfile::LoopContinuation(trip_count))
}

/// Lower the body inside its loop context, discharge what the iteration owes,
/// and close the back-edge.
///
/// Answers the back-edge branch when it *is* the latch — that is, when no
/// dedicated update block exists for LLVM's `!llvm.loop` metadata to hang off
/// instead.
pub(super) fn emit_body_and_latch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: LoopShape,
    blocks: &LoopBlocks<'ctx>,
    body: &HirBlock,
    scope: IterationScope,
) -> Result<Option<Instruction<'ctx>>, CodegenError> {
    cg.ir().position(blocks.body);
    let continue_target = blocks.continue_target(shape);

    let arena_mark = scope
        .arena_per_iteration
        .then(|| arena_inline::emit_arena_mark(cg))
        .transpose()?;
    // Captured beside the bump position and gated separately: both calls land
    // in the hot loop, and a body of plain data — what the per-iteration arena
    // exists for — must keep paying nothing.
    let arena_finalizer_mark = scope
        .arena_finalizers_per_iteration
        .then(|| arena_finalizer::emit_mark(cg))
        .transpose()?;

    let ffi_string_depth = cg.push_loop_context(
        continue_target,
        blocks.exit,
        arena_mark,
        arena_finalizer_mark,
    );
    lower_block(cg, body)?;

    // End-of-iteration cleanups before the back-edge, exactly as `break` and
    // `continue` run them in `stmt::break_continue`.
    if !cg.current_block_is_terminated() {
        // Free this iteration's owned FFI strings, or the slot is overwritten
        // next iteration without a free. Only non-escaping strings register
        // here, and the freed slot is nulled so the exit sweep never re-frees.
        cg.emit_owned_ffi_string_frees_above_depth(ffi_string_depth)?;
        // This iteration's registered teardowns run **before** the rewind:
        // their objects live in the chunks it is about to hand back, and the
        // next iteration bumps into those same chunks.
        if let Some(at) = arena_finalizer_mark {
            arena_finalizer::emit_run_to(cg, at)?;
        }
        if let Some(mark) = arena_mark {
            arena_inline::emit_arena_reset_to_mark(cg, mark)?;
        }
    }
    cg.state.scopes.loop_stack.pop();

    if cg.current_block_is_terminated() {
        return Ok(None);
    }
    let br = cg.ir().br(continue_target)?;
    // With no dedicated update block, the back-edge just emitted IS the latch.
    Ok(blocks.update.is_none().then_some(br))
}

/// Emit a `for`'s update block, answering its branch — which is the latch
/// whenever the block exists.
pub(super) fn emit_update_block<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blocks: &LoopBlocks<'ctx>,
    update: Option<&HirExpr>,
) -> Result<Option<Instruction<'ctx>>, CodegenError> {
    let Some(update_bb) = blocks.update else {
        return Ok(None);
    };
    cg.ir().position(update_bb);
    if let Some(u) = update {
        let _ = cg.lower_expr(u)?;
    }
    Ok(Some(cg.ir().br(blocks.header)?))
}
