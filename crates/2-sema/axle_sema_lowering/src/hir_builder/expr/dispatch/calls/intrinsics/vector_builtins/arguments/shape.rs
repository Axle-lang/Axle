//! Type-shape helpers + arg validators shared across op modules.
//!
//! Every per-op `build_*` function in the parent module reaches for
//! the same handful of "is this an `f32x8`?" / "is this an integer
//! index?" predicates plus the matching diagnostic factories. They
//! live here so the per-op files stay focused on op shape and don't
//! drift on type-check spellings.
//!
//! `VectorShape` itself (the `(elem, lanes)` carrier) is defined in
//! `axle_hir_core::vector` so codegen + sema agree on the shape.

use axle_diagnostics::Span;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::vector::{VectorElem, VectorOp, VectorShape};

use axle_hir::expr::{HirExpr, HirExprKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::literals;
use crate::int_eval;

/// `true` when `ty` is the lane scalar of `elem` — `HirType::F32` for
/// `VectorElem::F32`, `HirType::U8` for `VectorElem::U8`.
///
/// Exact, signedness included: a `u32x4` lane is a `u32` and an `i32` is not
/// one. Answering the *bit* type instead lets a signed value enter an unsigned
/// vector with nothing said — the same mix E0037 refuses on scalars, waved
/// through one level down.
pub(in super::super) fn type_matches_scalar(ty: &HirType, elem: VectorElem) -> bool {
    elem.to_hir_type() == *ty
}

/// Give a bare literal in lane position the lane's own type.
///
/// An integer literal takes it when the value fits — the same rule the binary
/// operators apply, and here it needs no asymmetry: a lane demands its exact
/// type, so there is no promotion whose meaning adopting could change.
/// `u32x4(1, 2, 3, 4)` means four `u32`s, and `i8x16(1, …)` means sixteen
/// `i8`s — neither has ever meant an `i32`. One that does not fit is left
/// alone, so `u8x16(300, …)` is reported against the lane type rather than
/// silently truncated.
///
/// A float literal takes an `f32` lane the way `let x : f32 = 1.5` takes its
/// slot, so `f32x8::splat(1.0)` means eight `f32`s rather than an `f64`
/// refused.
pub(in super::super) fn adopt_lane_literal(arg: &mut HirExpr, elem: VectorElem) {
    let lane = elem.to_hir_type();

    match matches!(arg.kind, HirExprKind::FloatLiteral(_)) {
        true => literals::adopt_float_literal_width(arg, &lane),
        false => literals::adopt_literal_type(arg, &lane),
    };
}

/// Validate that `arg` is an array of the lane scalar — `elem[]` or
/// `elem[N]`. Emits `vector_method_arg_type` (E0716) on mismatch.
/// Returns `true` when admissible; a `false` result gates HIR
/// construction so a mistyped buffer never reaches the `load`/`store`
/// GEP in codegen.
pub(in super::super) fn check_array_buf_arg(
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
/// specific `i64` would wrongly imply a narrow-cast is needed. The lane-index
/// slot reads the same name through [`check_integer_index_arg`].
const INDEX_ARG_EXPECTED_TY: &str = "integer";

/// Validate that `arg` is an integer scalar — the index slot of
/// `Tx<L>.load(buf, i)` / `.store(buf, i, v)`. Returns `true` when
/// admissible; a `false` result gates HIR construction so a non-integer
/// index never reaches `compute_index_gep` in codegen.
pub(in super::super) fn check_integer_index_arg(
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

/// Display name of the expected mask type in a shuffle diagnostic: the index
/// count is the caller's to choose, so no length is advised.
const SHUFFLE_INDICES_EXPECTED_TY: &str = "a constant i32[] index array";

/// Validate the `indices` argument of `v.shuffle(…)` and fold it to the
/// constant lane indices the mask needs, each checked against `bound` — the
/// receiver's lane count, or twice it when a second vector is shuffled in.
///
/// Returns `Some(values)`, in order, only when the mask is admissible; `None`
/// means a diagnostic was already emitted and the caller recovers with an
/// `Error` node. How many indices there may be is the caller's rule: the count
/// is the result's lane count, which [`super::shuffle`] checks against the
/// shapes a program can name.
///
/// The argument must be an inline `i32` array literal (E0716 otherwise): a
/// `shufflevector` mask is a constant, and only a literal lets every entry be
/// const-folded here — a `let`-bound array would need its initialiser followed
/// through reassignment, which sema does not track for arrays. Each entry is
/// folded by `int_eval::try_eval`; one outside `[0, bound)` or one that does
/// not fold is refused (E0716), since an index past the operands would select
/// a poison lane.
pub(in super::super) fn check_shuffle_indices_arg(
    ctx: &mut LowerCtx,
    arg: &HirExpr,
    shape: VectorShape,
    bound: u32,
    span: Span,
) -> Option<Vec<i128>> {
    let type_ok = matches!(
        &arg.ty,
        HirType::Array {
            elem,
            size: ArraySize::Static(n),
        } if **elem == HirType::I32 && *n > 0
    );
    let elems = match &arg.kind {
        HirExprKind::ArrayInit(elems) if type_ok => elems,
        HirExprKind::ArrayInit(_) => {
            ctx.err(SemanticError::vector_method_arg_type(
                &shape.name(),
                VectorOp::Shuffle.method_name(),
                SHUFFLE_INDICES_EXPECTED_TY,
                &ctx.pretty_type(&arg.ty),
                span,
            ));
            return None;
        }
        _ => {
            ctx.err(SemanticError::vector_shuffle_index_not_const(
                &shape.name(),
                span,
            ));
            return None;
        }
    };

    let mut all_ok = true;
    let mut values = Vec::with_capacity(elems.len());
    for elem in elems {
        match int_eval::try_eval(elem) {
            Some(v) if v < 0 || v >= i128::from(bound) => {
                ctx.err(SemanticError::vector_shuffle_index_out_of_range(
                    &shape.name(),
                    v,
                    bound,
                    span,
                ));
                all_ok = false;
            }
            Some(v) => values.push(v),
            None => {
                ctx.err(SemanticError::vector_shuffle_index_not_const(
                    &shape.name(),
                    span,
                ));
                all_ok = false;
            }
        }
    }
    all_ok.then_some(values)
}

#[cfg(test)]
mod tests {
    use crate::hir_builder::expr::literals;

    use super::*;

    const FITS_I8: i128 = 100;
    const PAST_I8: i128 = 300;
    const FLOAT_VALUE: f64 = 1.5;

    fn span() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn test_adopt_lane_literal_integer_that_fits_takes_the_lane_type() {
        for elem in [VectorElem::I8, VectorElem::U8, VectorElem::I32] {
            let mut ctx = LowerCtx::new();
            let mut arg = literals::int_literal(&mut ctx, FITS_I8, span());

            adopt_lane_literal(&mut arg, elem);

            assert_eq!(arg.ty, elem.to_hir_type());
        }
    }

    #[test]
    fn test_adopt_lane_literal_integer_past_the_lane_is_left_for_the_diagnostic() {
        let mut ctx = LowerCtx::new();
        let mut arg = literals::int_literal(&mut ctx, PAST_I8, span());

        adopt_lane_literal(&mut arg, VectorElem::U8);

        assert_eq!(arg.ty, HirType::I32);
    }

    #[test]
    fn test_adopt_lane_literal_float_takes_an_f32_lane_and_leaves_an_f64_one() {
        let mut ctx = LowerCtx::new();
        let mut narrow = literals::float_literal(&mut ctx, FLOAT_VALUE, span());
        let mut wide = literals::float_literal(&mut ctx, FLOAT_VALUE, span());

        adopt_lane_literal(&mut narrow, VectorElem::F32);
        adopt_lane_literal(&mut wide, VectorElem::F64);

        assert_eq!(narrow.ty, HirType::F32);
        assert_eq!(wide.ty, HirType::F64);
    }

    #[test]
    fn test_adopt_lane_literal_value_that_is_not_a_literal_keeps_its_type() {
        let mut ctx = LowerCtx::new();
        let mut arg = literals::bool_literal(&mut ctx, true, span());

        adopt_lane_literal(&mut arg, VectorElem::I8);

        assert_eq!(arg.ty, HirType::Bool);
    }
}
