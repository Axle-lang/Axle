//! The phases a `while` / `do-while` / `for` is emitted in.
//!
//! What [`super::builder::HirLoopBuilder`] runs. Each phase answers one question —
//! which blocks exist, what the header tests, what an iteration owes at its
//! end, and which branch LLVM should hang `!llvm.loop` off.
//!
//! Entry: the builder positioned in the preheader, the loop's payload already
//! destructured. Exit: the builder at the loop's exit block, every block
//! terminated.

use alloc::{arena_finalizer, arena_inline};

use axle_hir_core::verdict::HirTripCount;

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBlock, HirLoopMeta};

use axle_codegen_llvm_kernel::ir::{Block, Instruction};
use axle_codegen_llvm_kernel::regions::{LoopSkeleton, LoopSkeletonLabels};

use super::shape::LoopShape;
use crate::dispatch_stmt::lower_block;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::optimization::metadata::branch_weights::{self, BranchProfile};
use crate::{alloc, ProgramCodegen};

/// Whether a `for` header carries an update expression.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UpdateStep {
    Present,
    Absent,
}

/// Appends every block the shape needs before any is filled, through
/// [`LoopSkeleton`]: the branches cross, so the order they exist in is the
/// source's.
///
/// The header holds the condition, which for a `do-while` is the *post*-body
/// test so the body can `continue` to it. `update` exists only for a `for`
/// with an update expression.
///
/// # Errors
/// [`CodegenError::Internal`] when the builder sits on a terminated block or
/// on no function, neither a shape a program can produce.
pub(super) fn open_blocks<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    shape: LoopShape,
    update_step: UpdateStep,
) -> Result<LoopSkeleton<'ctx>, CodegenError> {
    let (header, body, exit) = shape.block_labels();
    let has_update = matches!(shape, LoopShape::For) && update_step == UpdateStep::Present;
    let blocks = LoopSkeleton::open(
        &cg.ir(),
        LoopSkeletonLabels {
            header,
            body,
            update: has_update.then_some(labels::LL_FOR_UPDATE),
            exit,
        },
    )?;
    Ok(blocks)
}

/// Where a `continue` lands: a `for`'s update block when it has one, else the
/// header (a `do-while`'s post-body test).
fn continue_target<'ctx>(blocks: &LoopSkeleton<'ctx>, shape: LoopShape) -> Block<'ctx> {
    match shape {
        LoopShape::While | LoopShape::DoWhile => blocks.header,
        LoopShape::For => blocks.update.unwrap_or(blocks.header),
    }
}

/// How each iteration brackets its arena scope.
///
/// Built from the stamped meta because sema stamps the teardown half only
/// under the rewind half: a body that is not per-iteration scoped rewinds with
/// its function, which runs its own registered teardowns. Taking the meta, not
/// two flags, stops a caller setting the rewind and forgetting the teardowns it
/// owes, and the pair "teardowns without rewind" has no variant.
#[derive(Clone, Copy, Default)]
pub(super) enum IterationScope {
    /// The iteration rewinds the arena at each exit edge.
    Rewind,
    /// The iteration rewinds, and the rewind first runs the teardowns the body
    /// registered.
    RewindWithFinalizers,
    /// The arena is left to the enclosing function.
    #[default]
    Unscoped,
}

impl IterationScope {
    /// The scope sema stamped on a loop: `loop_arena_scope` stamps the flags
    /// only once it has proved no arena value outlives the iteration.
    pub(super) fn of(meta: &HirLoopMeta) -> Self {
        match (
            meta.arena_per_iteration,
            meta.arena_finalizers_per_iteration,
        ) {
            (false, _) => Self::Unscoped,
            (true, false) => Self::Rewind,
            (true, true) => Self::RewindWithFinalizers,
        }
    }

    /// Whether the iteration takes a bump mark to rewind to.
    fn rewinds(self) -> bool {
        match self {
            Self::Rewind | Self::RewindWithFinalizers => true,
            Self::Unscoped => false,
        }
    }

    /// Whether the rewind has registered teardowns to run first.
    fn runs_finalizers(self) -> bool {
        match self {
            Self::RewindWithFinalizers => true,
            Self::Rewind | Self::Unscoped => false,
        }
    }
}

/// What a loop header tests and where the test leads.
pub(super) struct HeaderTest<'a, 'ctx> {
    pub(super) shape: LoopShape,
    pub(super) condition: Option<&'a HirExpr>,
    pub(super) blocks: &'a LoopSkeleton<'ctx>,
    pub(super) trip_count: HirTripCount,
}

/// Emits the header's test and the branch it drives, for all three shapes.
///
/// A `while` or `for` may have no condition (an infinite loop falls through to
/// the body); a `do-while`'s header *is* its post-body test, so a missing one is
/// a lowering breach.
pub(super) fn emit_condition<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    test: HeaderTest<'_, 'ctx>,
) -> Result<(), CodegenError> {
    let HeaderTest {
        shape,
        condition,
        blocks,
        trip_count,
    } = test;
    cg.ir().position(blocks.header);
    let cond = match (shape, condition) {
        (_, Some(c)) => cg.lower_cond(c)?,
        (LoopShape::DoWhile, None) => return Err(internal_err(msg::DO_WHILE_NO_CONDITION)),
        (_, None) => cg.const_bool(true),
    };

    let br = cg.ir().cond_br(cond, blocks.body, blocks.exit)?;
    branch_weights::attach(cg.md(), br, BranchProfile::LoopContinuation(trip_count))
}

/// The blocks one iteration's body is wired between; a `continue` in the body
/// jumps to `continue_target`, the block that runs the loop's next step.
pub(super) struct IterationSites<'ctx> {
    pub(super) body_bb: Block<'ctx>,
    pub(super) continue_target: Block<'ctx>,
    pub(super) exit_bb: Block<'ctx>,
}

/// Lowers one iteration's body inside its loop context and discharges what the
/// iteration owes on its fall-through edge: the arena rewind and the owned FFI
/// strings, as `break` and `continue` do on their own edges
/// (`stmt::break_continue`). No terminator is emitted; the caller decides
/// whether the tail carries the step or branches to an update block.
pub(super) fn lower_iteration<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    sites: IterationSites<'ctx>,
    body: &HirBlock,
    scope: IterationScope,
) -> Result<(), CodegenError> {
    cg.ir().position(sites.body_bb);
    // The rewind then reclaims exactly this iteration's allocations.
    let arena_mark = scope
        .rewinds()
        .then(|| arena_inline::emit_arena_mark(cg))
        .transpose()?;
    // Gated apart from the bump mark: both calls land in the hot loop, and a
    // plain-data body must keep paying nothing.
    let arena_finalizer_mark = scope
        .runs_finalizers()
        .then(|| arena_finalizer::emit_mark(cg))
        .transpose()?;

    let ffi_string_depth = cg.push_loop_context(
        sites.continue_target,
        sites.exit_bb,
        arena_mark,
        arena_finalizer_mark,
    );
    let body_result = lower_block(cg, body);
    cg.state.scopes.pop_loop()?;
    body_result?;

    // A self-terminated body needs neither cleanup: its edges carry their own.
    if !cg.current_block_is_terminated() {
        // Otherwise the slot is overwritten next iteration without a free. Only
        // non-escaping strings register, and the freed slot is nulled.
        cg.emit_owned_ffi_string_frees_above_depth(ffi_string_depth)?;
        cg.emit_arena_scope_exit(arena_finalizer_mark, arena_mark)?;
    }
    Ok(())
}

/// One iteration of a loop: its shape, blocks, body and arena scope.
pub(super) struct LoopIteration<'a, 'ctx> {
    pub(super) shape: LoopShape,
    pub(super) blocks: &'a LoopSkeleton<'ctx>,
    pub(super) body: &'a HirBlock,
    pub(super) scope: IterationScope,
}

/// Lowers the body inside its loop context, discharges what the iteration owes,
/// and closes the back-edge.
///
/// Answers the back-edge branch when it *is* the latch, that is when no
/// dedicated update block exists for LLVM's `!llvm.loop` metadata to hang off.
pub(super) fn emit_body_and_latch<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    iteration: LoopIteration<'_, 'ctx>,
) -> Result<Option<Instruction<'ctx>>, CodegenError> {
    let LoopIteration {
        shape,
        blocks,
        body,
        scope,
    } = iteration;
    let continue_target = continue_target(blocks, shape);
    let sites = IterationSites {
        body_bb: blocks.body,
        continue_target,
        exit_bb: blocks.exit,
    };
    lower_iteration(cg, sites, body, scope)?;

    if cg.current_block_is_terminated() {
        return Ok(None);
    }
    let br = cg.ir().br(continue_target)?;
    // With no dedicated update block, the back-edge just emitted IS the latch.
    Ok(blocks.update.is_none().then_some(br))
}

/// Emits a `for`'s update block and answers its branch, which is the latch
/// whenever the block exists.
pub(super) fn emit_update_block<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    blocks: &LoopSkeleton<'ctx>,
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
