//! The per-statement entry points of the loop family: `while`, `do-while`,
//! `for` and `for x of`, each translating a stamped statement into a
//! [`HirLoopBuilder`] (or, for a range, the range plan).
//!
//! Entry: the statement dispatcher's loop arms. Exit: the loop is emitted and
//! the builder sits on the exit block.

use axle_hir_core::LoopUnrollDirective;

use super::builder::HirLoopBuilder;
use super::range;
use super::shape::LoopShape;
use crate::error::{self, msg, CodegenError};
use crate::ProgramCodegen;

/// Lowers `while (cond) { body }`.
pub(crate) fn lower_while<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    w: &axle_hir::HirWhileStmt,
) -> Result<(), CodegenError> {
    let hint = vectorize_hint_from_directive(w.meta.unroll_directive);
    HirLoopBuilder::new(cg, LoopShape::While)
        .with_condition(&w.condition)
        .with_vectorize_hint(hint)
        .with_arena_scope(&w.meta)
        .with_bounds_prechecks(&w.bounds_prechecks)
        .with_trip_count(w.meta.trip_count)
        .build(&w.body)
}

/// Lowers `do { body } while (cond)`.
pub(crate) fn lower_do_while<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dw: &axle_hir::HirDoWhileStmt,
) -> Result<(), CodegenError> {
    let hint = vectorize_hint_from_directive(dw.meta.unroll_directive);
    HirLoopBuilder::new(cg, LoopShape::DoWhile)
        .with_condition(&dw.condition)
        .with_vectorize_hint(hint)
        .with_arena_scope(&dw.meta)
        .with_trip_count(dw.meta.trip_count)
        .build(&dw.body)
}

/// Converts the sema-stamped [`LoopUnrollDirective`] into the hint
/// [`HirLoopBuilder::with_vectorize_hint`] takes. `NoVectorize` maps to
/// `Disable`, so a shape proven counter-productive is not auto-vectorised.
pub(crate) fn vectorize_hint_from_directive(
    directive: axle_hir_core::LoopUnrollDirective,
) -> Option<axle_common::VectorizeHint> {
    use axle_common::VectorizeHint;

    match directive {
        LoopUnrollDirective::Inherit => None,
        LoopUnrollDirective::Source(h) => Some(h),
        LoopUnrollDirective::Disable => Some(VectorizeHint::UnrollDisable),
        LoopUnrollDirective::Boost(n) => Some(VectorizeHint::Unroll(n.get())),
        LoopUnrollDirective::NoVectorize => Some(VectorizeHint::Disable),
    }
}

/// Lowers `for (init; cond; update) { body }`; each part is optional.
pub(crate) fn lower_for_loop<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fl: &axle_hir::HirForLoopStmt,
) -> Result<(), CodegenError> {
    let hint = vectorize_hint_from_directive(fl.meta.unroll_directive);
    let mut b = HirLoopBuilder::new(cg, LoopShape::For)
        .with_vectorize_hint(hint)
        .with_arena_scope(&fl.meta)
        .with_bounds_prechecks(&fl.bounds_prechecks)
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

/// Lowers a `for x of <iterable>` statement.
///
/// `Range` is the only iterable type that reaches codegen: sema desugars arrays
/// and iteration-protocol classes into a `Range` loop and refuses the rest with
/// E0517.
///
/// The other arms are spelled out rather than folded into a `_` so that a
/// new iterable type breaks this build until its lowering is written, and they
/// answer with a typed internal error.
pub(crate) fn lower_for_of<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fo: &axle_hir::HirForOfStmt,
) -> Result<(), CodegenError> {
    use axle_hir_core::HirType;

    match &fo.iterable.ty {
        HirType::Range(elem_ty) => {
            // Sema already combined the source `@vectorize` hint with its
            // heuristic detectors into one decision.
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
                    inclusive_step: fo.meta.inclusive_step,
                },
            )
        }
        HirType::Bounded { .. }
        | HirType::I8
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
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => Err(error::internal_err(
            msg::FOR_OVER_NON_RANGE_LEAKED_PAST_SEMA,
        )),
    }
}
