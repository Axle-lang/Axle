//! Type-shape helpers + arg validators shared across op modules.
//!
//! Every per-op `build_*` function in the parent module reaches for
//! the same handful of "is this an `f32x8`?" / "is this an integer
//! index?" predicates plus the matching diagnostic factories. They
//! live here so the per-op files stay focused on op shape and don't
//! drift on type-check spellings.
//!
//! `VectorShape` itself (the `(elem, lanes)` carrier) is defined in
//! `axle_hir::expr::vector_op` so codegen + sema agree on the shape.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::int_eval;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, VectorElem, VectorOp, VectorShape};

/// `true` when `ty` is the scalar (bit) form of `elem` — e.g.
/// `HirType::F32` for `VectorElem::F32`. Unsigned lanes share their
/// signed counterpart's bit type (`u8` lane ↔ `i8` scalar), since Axle
/// has no unsigned scalar.
pub(super) fn type_matches_scalar(ty: &HirType, elem: VectorElem) -> bool {
    elem.to_hir_type() == *ty
}

/// Validate that `arg` is an array of the lane scalar — `elem[]` or
/// `elem[N]`. Emits `vector_method_arg_type` (E0716) on mismatch.
/// Returns `true` when admissible; a `false` result gates HIR
/// construction so a mistyped buffer never reaches the `load`/`store`
/// GEP in codegen.
pub(super) fn check_array_buf_arg(
    ctx: &mut LowerCtx,
    arg: &HirExpr,
    shape: VectorShape,
    op: VectorOp,
    span: Span,
) -> bool {
    let elem_match = arg
        .ty
        .peel_indexable()
        .map(|e| *e == shape.elem.to_hir_type())
        .unwrap_or(false);
    if !elem_match {
        let expected = format!("{}[]", shape.elem.name());
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            &expected,
            &ctx.pretty_type(&arg.ty),
            span,
        ));
    }
    elem_match
}

/// Diagnostic-side display name of the expected integer type for
/// the `i` slot of `Tx<L>.load(buf, i)` / `.store(buf, i, v)`. Any
/// integer width is accepted at sema (codegen widens to `i64` via
/// `compute_index_gep`), so the display says `integer` — advising a
/// specific `i64` would wrongly imply a narrow-cast is needed. Matches
/// `LANE_INDEX_EXPECTED_TY` in `lane.rs`.
const INDEX_ARG_EXPECTED_TY: &str = "integer";

/// Validate that `arg` is an integer scalar — the index slot of
/// `Tx<L>.load(buf, i)` / `.store(buf, i, v)`. Returns `true` when
/// admissible; a `false` result gates HIR construction so a non-integer
/// index never reaches `compute_index_gep` in codegen.
pub(super) fn check_integer_index_arg(
    ctx: &mut LowerCtx,
    arg: &HirExpr,
    shape: VectorShape,
    op: VectorOp,
    span: Span,
) -> bool {
    if !arg.ty.is_integer() {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            op.method_name(),
            INDEX_ARG_EXPECTED_TY,
            &ctx.pretty_type(&arg.ty),
            span,
        ));
        return false;
    }
    true
}

/// Validate the `indices` argument of `Tx<L>.shuffle(v, indices)`.
/// Returns `true` only when the mask is admissible; a `false` result
/// gates HIR construction so an out-of-range or non-constant mask never
/// reaches the `shufflevector` in codegen, whose mask is required to be
/// a compile-time constant.
///
/// Two-stage check:
/// 1. Surface type: must be `i32[lanes]` (a static array of the correct
///    length). Any other type is rejected with E0716.
/// 2. Value range: when the argument is an `ArrayInit` literal, each
///    element is const-folded via `int_eval::try_eval`; a value outside
///    `[0, 2 * lanes)` is rejected with E0716, and an element that does
///    not const-fold is rejected as non-constant (E0716) — a
///    `shufflevector` mask is fixed at compile time.
pub(super) fn check_shuffle_indices_arg(
    ctx: &mut LowerCtx,
    arg: &HirExpr,
    shape: VectorShape,
    span: Span,
) -> bool {
    let type_ok = matches!(
        &arg.ty,
        HirType::Array {
            elem,
            size: axle_hir::ArraySize::Static(n),
        } if **elem == HirType::I32 && *n == shape.lanes as u64
    );
    if !type_ok {
        let expected = format!("i32[{}]", shape.lanes);
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(),
            VectorOp::Shuffle.method_name(),
            &expected,
            &ctx.pretty_type(&arg.ty),
            span,
        ));
        return false;
    }
    // Type is correct: every element must const-fold to an in-range value.
    let mut all_ok = true;
    if let HirExprKind::ArrayInit(elems) = &arg.kind {
        let valid_hi = 2 * shape.lanes as i64;
        for elem in elems {
            match int_eval::try_eval(elem) {
                Some(v) if v < 0 || v >= valid_hi => {
                    ctx.err(SemanticError::vector_shuffle_index_out_of_range(
                        &shape.name(),
                        v,
                        shape.lanes,
                        span,
                    ));
                    all_ok = false;
                }
                Some(_) => {}
                None => {
                    ctx.err(SemanticError::vector_shuffle_index_not_const(
                        &shape.name(),
                        span,
                    ));
                    all_ok = false;
                }
            }
        }
    }
    // A non-`ArrayInit` mask (a variable `i32[lanes]`) currently skips the
    // element-value / const-ness validation above. Closing that soundly
    // requires const-evaluating the variable's known value (a blanket
    // rejection over-rejects a const-initialised local that codegen does
    // handle) — tracked as a residual in `.claude/roadmap/remaining.md`.
    all_ok
}
