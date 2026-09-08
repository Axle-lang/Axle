//! Unified loop lowering for `while` / `do-while` / `for`.
//!
//! [`HirLoopBuilder`] captures the variation as [`LoopShape`] and
//! runs the shared plumbing in one place: allocate basic blocks,
//! seed the pre-header branch, position on the condition block,
//! push a `LoopContext` (via `push_loop_context`), lower the body,
//! conditionally branch
//! back, land on the exit block.

use super::dispatch_stmt::lower_block;
use super::optimization::metadata::branch_weights::{self, BranchProfile};
use super::ProgramCodegen;
use super::{alloc, dispatch_stmt};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use axle_hir::{HirBlock, HirExpr, HirStmt, HirTripCount};
use inkwell::values::InstructionValue;

/// Which kind of loop is being lowered. Determines where the
/// condition lives and where `continue` branches.
#[derive(Clone, Copy, Debug)]
pub(super) enum LoopShape {
    /// `while (cond) { body }` — condition in the header block;
    /// `continue` branches to the header.
    While,
    /// `do { body } while (cond)` — body first, condition after;
    /// `continue` branches to the condition block.
    DoWhile,
    /// `for (init; cond; update) { body }` — init before the
    /// header, condition in the header, optional update block;
    /// `continue` branches to the update block (or header if
    /// there is no update).
    For,
}

pub(super) struct HirLoopBuilder<'cg, 'ctx, 'hir, 'r> {
    cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
    shape: LoopShape,
    init: Option<&'r HirStmt>,
    condition: Option<&'r HirExpr>,
    update: Option<&'r HirExpr>,
    vectorize_hint: Option<axle_common::VectorizeHint>,
    arena_per_iteration: bool,
    /// `HirLoopMeta::arena_finalizers_per_iteration` — implied by the flag
    /// above, and gated apart from it because the pair of calls it emits lands
    /// in the hot loop.
    arena_finalizers_per_iteration: bool,
    bounds_prechecks: &'r [axle_hir::HirBoundsPrecheck],
    /// `HirLoopMeta::trip_count` — what sema proved about how many times
    /// this loop runs. The back-edge `!prof` weight is a function of it.
    trip_count: HirTripCount,
}

impl<'cg, 'ctx, 'hir, 'r> HirLoopBuilder<'cg, 'ctx, 'hir, 'r> {
    pub(super) fn new(cg: &'cg mut ProgramCodegen<'ctx, 'hir>, shape: LoopShape) -> Self {
        Self {
            cg,
            shape,
            init: None,
            condition: None,
            update: None,
            vectorize_hint: None,
            arena_per_iteration: false,
            arena_finalizers_per_iteration: false,
            bounds_prechecks: &[],
            trip_count: HirTripCount::Unknown,
        }
    }

    pub(super) fn with_bounds_prechecks(
        mut self,
        prechecks: &'r [axle_hir::HirBoundsPrecheck],
    ) -> Self {
        self.bounds_prechecks = prechecks;
        self
    }

    pub(super) fn with_init(mut self, init: &'r HirStmt) -> Self {
        self.init = Some(init);
        self
    }

    pub(super) fn with_condition(mut self, condition: &'r HirExpr) -> Self {
        self.condition = Some(condition);
        self
    }

    pub(super) fn with_update(mut self, update: &'r HirExpr) -> Self {
        self.update = Some(update);
        self
    }

    pub(super) fn with_vectorize_hint(mut self, hint: Option<axle_common::VectorizeHint>) -> Self {
        self.vectorize_hint = hint;
        self
    }

    /// Both halves of the loop's arena scope, taken together because the
    /// second is meaningless without the first: a body that is not
    /// per-iteration scoped rewinds with its function, which runs its own
    /// registered teardowns. Passing them as one pair is what stops a caller
    /// from setting the rewind and forgetting the teardowns it now owes.
    pub(super) fn with_arena_scope(mut self, per_iteration: bool, finalizers: bool) -> Self {
        self.arena_per_iteration = per_iteration;
        self.arena_finalizers_per_iteration = finalizers;
        self
    }

    pub(super) fn with_trip_count(mut self, trip_count: HirTripCount) -> Self {
        self.trip_count = trip_count;
        self
    }

    /// Emit the full loop — BBs, terminators, body, and the break /
    /// continue context — then leave the builder positioned on the
    /// exit block so subsequent statements drop in naturally.
    pub(super) fn build(self, body: &HirBlock) -> Result<(), CodegenError> {
        let Self {
            cg,
            shape,
            init,
            condition,
            update,
            vectorize_hint,
            arena_per_iteration,
            arena_finalizers_per_iteration,
            bounds_prechecks,
            trip_count,
        } = self;

        if let Some(i) = init {
            dispatch_stmt::lower(cg, i)?;
        }

        // Hoisted bounds prechecks — emitted in the preheader (the current
        // block) before the branch into the header, so a failing bound traps
        // once and the body's `arr[i]` guards were flipped to `Elided`
        // (`hir_analyses::loop_bounds_hoist`).
        precheck::emit_bounds_prechecks(cg, bounds_prechecks)?;

        let function = cg.current_function()?;
        let (header_label, body_label, exit_label) = labels_for(shape);
        let header_bb = cg.ir().append_in(function, header_label);
        let body_bb = cg.ir().append_in(function, body_label);
        let update_bb = if matches!(shape, LoopShape::For) && update.is_some() {
            Some(cg.ir().append_in(function, labels::LL_FOR_UPDATE))
        } else {
            None
        };
        let exit_bb = cg.ir().append_in(function, exit_label);

        // Pre-header: jump into whichever block evaluates first.
        let first = match shape {
            LoopShape::While | LoopShape::For => header_bb,
            LoopShape::DoWhile => body_bb,
        };
        cg.ir().br(first)?;

        // Header / condition block.
        cg.ir().position(header_bb);
        match shape {
            LoopShape::While | LoopShape::For => {
                let cond = match condition {
                    Some(c) => cg.lower_int(c)?,
                    // Infinite loop — fall through to the body.
                    None => cg.const_bool(true),
                };
                let br = cg.ir().cond_br(cond, body_bb, exit_bb)?;
                branch_weights::attach(
                    cg.context,
                    br,
                    BranchProfile::LoopContinuation(trip_count),
                )?;
            }
            LoopShape::DoWhile => {
                // The header block is the post-body condition. We
                // emit the cond + back-edge here so the body can
                // `continue` to it.
                let cond_expr =
                    condition.ok_or_else(|| internal_err(msg::DO_WHILE_NO_CONDITION))?;
                let cond = cg.lower_int(cond_expr)?;
                let br = cg.ir().cond_br(cond, body_bb, exit_bb)?;
                branch_weights::attach(
                    cg.context,
                    br,
                    BranchProfile::LoopContinuation(trip_count),
                )?;
            }
        }

        // Body — push the loop context so break / continue resolve.
        cg.ir().position(body_bb);
        let continue_target = match shape {
            LoopShape::While => header_bb,
            LoopShape::DoWhile => header_bb, // header is the cond block here
            LoopShape::For => update_bb.unwrap_or(header_bb),
        };
        let arena_mark = if arena_per_iteration {
            Some(alloc::arena_inline::emit_arena_mark(cg)?)
        } else {
            None
        };
        // Captured beside the bump position, and gated separately: these two
        // calls land in the hot loop, and a body of plain data — what the
        // per-iteration arena exists for — must keep paying nothing.
        let arena_finalizer_mark = if arena_finalizers_per_iteration {
            Some(alloc::arena_finalizer::emit_mark(cg)?)
        } else {
            None
        };
        let ffi_string_depth =
            cg.push_loop_context(continue_target, exit_bb, arena_mark, arena_finalizer_mark);
        lower_block(cg, body)?;
        // End-of-iteration cleanups before the back-edge, as break /
        // continue do in `stmt::break_continue`.
        if !cg.current_block_is_terminated() {
            // Free this iteration's owned FFI strings — else the slot is
            // overwritten next iteration without a free. Only non-escaping
            // strings register here; the freed slot is nulled so the exit
            // sweep never re-frees.
            cg.emit_owned_ffi_string_frees_above_depth(ffi_string_depth)?;
            // This iteration's registered teardowns run **before** the rewind:
            // their objects live in the chunks it is about to hand back, and
            // the next iteration bumps into those same chunks.
            if let Some(at) = arena_finalizer_mark {
                alloc::arena_finalizer::emit_run_to(cg, at)?;
            }
            // Rewind the bump allocator to reuse the arena region.
            if let Some(mark) = arena_mark {
                alloc::arena_inline::emit_arena_reset_to_mark(cg, mark)?;
            }
        }
        cg.state.scopes.loop_stack.pop();
        // The body's tail closes the back-edge — that branch (or the
        // dedicated `update_bb` branch below) is the "loop latch"
        // LLVM looks at for `!llvm.loop` metadata. Capture whichever
        // branch ends up being the latch and stamp the metadata onto
        // it once the loop has finished closing.
        let mut latch_br: Option<InstructionValue<'ctx>> = None;
        if !cg.current_block_is_terminated() {
            let br = cg.ir().br(continue_target)?;
            if update_bb.is_none() {
                // No dedicated update block — the back-edge we just
                // emitted IS the latch.
                latch_br = Some(br);
            }
        }

        // Update block (for-loop only).
        if let Some(ub) = update_bb {
            cg.ir().position(ub);
            if let Some(u) = update {
                let _ = cg.lower_expr(u)?;
            }
            let br = cg.ir().br(header_bb)?;
            latch_br = Some(br);
        }

        if let (Some(br), Some(hint)) = (latch_br, vectorize_hint) {
            metadata::attach_loop_metadata(cg, br, hint)?;
        }

        cg.ir().position(exit_bb);
        Ok(())
    }
}

fn labels_for(shape: LoopShape) -> (&'static str, &'static str, &'static str) {
    match shape {
        LoopShape::While => (
            labels::LL_WHILE_HEADER,
            labels::LL_WHILE_BODY,
            labels::LL_WHILE_EXIT,
        ),
        LoopShape::DoWhile => (labels::LL_DO_COND, labels::LL_DO_BODY, labels::LL_DO_EXIT),
        LoopShape::For => (
            labels::LL_FOR_HEADER,
            labels::LL_FOR_BODY,
            labels::LL_FOR_EXIT,
        ),
    }
}

// ── Public entry points ────────────────────────────────────────────

pub(super) fn lower_while<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    w: &axle_hir::HirWhileStmt,
) -> Result<(), CodegenError> {
    let hint = vectorize_hint_from_directive(w.meta.unroll_directive);
    HirLoopBuilder::new(cg, LoopShape::While)
        .with_condition(&w.condition)
        .with_vectorize_hint(hint)
        .with_arena_scope(
            w.meta.arena_per_iteration,
            w.meta.arena_finalizers_per_iteration,
        )
        .with_bounds_prechecks(&w.bounds_prechecks)
        .with_trip_count(w.meta.trip_count)
        .build(&w.body)
}

pub(super) fn lower_do_while<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dw: &axle_hir::HirDoWhileStmt,
) -> Result<(), CodegenError> {
    let hint = vectorize_hint_from_directive(dw.meta.unroll_directive);
    HirLoopBuilder::new(cg, LoopShape::DoWhile)
        .with_condition(&dw.condition)
        .with_vectorize_hint(hint)
        .with_arena_scope(
            dw.meta.arena_per_iteration,
            dw.meta.arena_finalizers_per_iteration,
        )
        .with_trip_count(dw.meta.trip_count)
        .build(&dw.body)
}

/// Convert the sema-stamped `LoopUnrollDirective` into the
/// `Option<VectorizeHint>` shape `HirLoopBuilder::with_vectorize_hint`
/// expects. `NoVectorize` maps to `Disable` so a shape proven counter-productive
/// is not auto-vectorised.
pub(in crate::hir_codegen) fn vectorize_hint_from_directive(
    directive: axle_hir::LoopUnrollDirective,
) -> Option<axle_common::VectorizeHint> {
    use axle_common::VectorizeHint;
    match directive {
        axle_hir::LoopUnrollDirective::Inherit => None,
        axle_hir::LoopUnrollDirective::Source(h) => Some(h),
        axle_hir::LoopUnrollDirective::Disable => Some(VectorizeHint::UnrollDisable),
        axle_hir::LoopUnrollDirective::Boost(n) => Some(VectorizeHint::Unroll(n.get())),
        axle_hir::LoopUnrollDirective::NoVectorize => Some(VectorizeHint::Disable),
    }
}

pub(super) fn lower_for_loop<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fl: &axle_hir::HirForLoopStmt,
) -> Result<(), CodegenError> {
    let hint = vectorize_hint_from_directive(fl.meta.unroll_directive);
    let mut b = HirLoopBuilder::new(cg, LoopShape::For)
        .with_vectorize_hint(hint)
        .with_arena_scope(
            fl.meta.arena_per_iteration,
            fl.meta.arena_finalizers_per_iteration,
        )
        .with_trip_count(fl.meta.trip_count);
    if let Some(i) = fl.init.as_deref() {
        b = b.with_init(i);
    }
    if let Some(c) = fl.condition.as_ref() {
        b = b.with_condition(c);
    }
    if let Some(u) = fl.update.as_ref() {
        b = b.with_update(u);
    }
    b.build(&fl.body)
}

/// Lower a `for x of <iterable>` statement.
///
/// `Range` is the only iterable shape Axle lowers today (the iterator
/// protocol has not landed). Every other `HirType` is matched
/// **explicitly** rather than via a `_` arm so that adding a future
/// iterable type (`Array`, an `Iterator` user type, …) breaks this
/// build until its lowering arm is written, instead of being silently
/// classified as "unsupported" at runtime (CONV-003's exhaustiveness
/// principle applied to the iterable type). The non-range arms emit a
/// `CodegenError::Unsupported`: `for x of <non-range>` is a genuine
/// user-facing limitation, surfaced loudly rather than hidden until
/// lld.
pub(super) fn lower_for_of<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fo: &axle_hir::HirForOfStmt,
) -> Result<(), CodegenError> {
    use axle_hir::HirType;
    match &fo.iterable.ty {
        HirType::Range(elem_ty) => {
            // Sema has already combined the source-level `@vectorize`
            // hint with the heuristic detectors (small-trip + nested →
            // disable, non-affine indexed read → boost) into one
            // decision attached to the loop payload. Codegen just reads
            // it — as it does every other field of the plan.
            let effective_hint = vectorize_hint_from_directive(fo.meta.unroll_directive);
            range::for_of_range(
                cg,
                &range::RangeLoopPlan {
                    pattern: &fo.pattern,
                    iterable: &fo.iterable,
                    elem_ty,
                    body: &fo.body,
                    vectorize_hint: effective_hint,
                    body_has_outer_continue: fo.has_outer_continue,
                    arena_per_iteration: fo.meta.arena_per_iteration,
                    arena_finalizers_per_iteration: fo.meta.arena_finalizers_per_iteration,
                    bounds_prechecks: &fo.bounds_prechecks,
                    trip_count: fo.meta.trip_count,
                },
            )
        }
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::ArenaRef(_, _)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TypeParam(_)
        | HirType::Error => Err(crate::error::unsupported(
            msg::UNSUPPORTED_FOR_OVER_NON_RANGE,
        )),
    }
}

mod idiom;
mod metadata;
mod precheck;
mod range;
pub(super) use idiom::{lower_array_copy, lower_array_fill, lower_array_move};
