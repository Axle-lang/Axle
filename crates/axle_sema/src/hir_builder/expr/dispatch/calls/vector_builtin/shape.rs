//! Type-shape helpers + arg validators shared across op modules.
//!
//! Every per-op `build_*` function in the parent module reaches for
//! the same handful of "is this an `f32x8`?" / "is this an integer
//! index?" predicates plus the matching diagnostic factories. They
//! live here so the per-op files stay focused on op shape and don't
//! drift on type-check spellings.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirType, VectorElem};

/// `true` when `ty` is the scalar form of `elem` — e.g. `HirType::F32`
/// for `VectorElem::F32`.
pub(super) fn type_matches_scalar(ty: &HirType, elem: VectorElem) -> bool {
    VectorElem::from_hir_type(ty) == Some(elem)
}

/// `true` when `ty` is exactly `Vec<elem, lanes>`.
pub(super) fn type_matches_vec(ty: &HirType, elem: VectorElem, lanes: u32) -> bool {
    match ty {
        HirType::Vec { elem: e, lanes: l } => {
            *l == lanes && VectorElem::from_hir_type(e) == Some(elem)
        }
        _ => false,
    }
}

/// `HirType::Vec { elem, lanes }` constructor — boxes `elem` once so
/// callers don't sprinkle `Box::new` everywhere.
pub(super) fn vec_hir_ty(elem: VectorElem, lanes: u32) -> HirType {
    HirType::Vec {
        elem: Box::new(elem.to_hir_type()),
        lanes,
    }
}

/// Lane-mask element kind paired with a value-lane type. `f32` data
/// pairs with `i32` mask, `f64` with `i64`, etc. — the bit width must
/// match so LLVM's `<L x i1>` truncation produces lanes that align
/// with the value-lane vector.
pub(super) fn integer_mask_elem(value_elem: VectorElem) -> VectorElem {
    match value_elem {
        VectorElem::F32 | VectorElem::I32 => VectorElem::I32,
        VectorElem::F64 | VectorElem::I64 => VectorElem::I64,
        VectorElem::I8 => VectorElem::I8,
        VectorElem::I16 => VectorElem::I16,
    }
}

/// Validate that `arg` is an array of the lane scalar — `elem[]` or
/// `elem[N]`. Emits `vector_method_arg_type` (E0716) on mismatch.
pub(super) fn check_array_buf_arg(
    ctx: &mut LowerCtx,
    arg: &HirExpr,
    elem: VectorElem,
    op: &str,
    ty_str: &str,
    span: Span,
) {
    let elem_match = arg
        .ty
        .peel_indexable()
        .and_then(VectorElem::from_hir_type)
        .map(|e| e == elem)
        .unwrap_or(false);
    if !elem_match {
        let expected = format!("{}[]", elem.name());
        ctx.err(SemanticError::vector_method_arg_type(
            ty_str,
            op,
            &expected,
            &ctx.pretty_type(&arg.ty),
            span,
        ));
    }
}

/// Validate that `arg` is an integer scalar — the index slot of
/// `Tx<L>.load(buf, i)` / `.store(buf, i, v)`.
pub(super) fn check_integer_index_arg(
    ctx: &mut LowerCtx,
    arg: &HirExpr,
    op: &str,
    ty_str: &str,
    span: Span,
) {
    if !arg.ty.is_integer() {
        ctx.err(SemanticError::vector_method_arg_type(
            ty_str,
            op,
            "i64",
            &ctx.pretty_type(&arg.ty),
            span,
        ));
    }
}

/// Validate the `indices` argument of `Tx<L>.shuffle(v, indices)`.
/// Expected shape: an `i32[lanes]` static array. The strict
/// const-fold + range check (each entry in `[0, 2*lanes)`) is gated
/// on int-eval being extended to array literals; today we only
/// ensure the surface type matches.
pub(super) fn check_shuffle_indices_arg(
    ctx: &mut LowerCtx,
    arg: &HirExpr,
    lanes: u32,
    ty_str: &str,
    span: Span,
) {
    let ok = matches!(
        &arg.ty,
        HirType::Array {
            elem,
            size: axle_hir::ArraySize::Static(n),
        } if **elem == HirType::I32 && *n == lanes as u64
    );
    if !ok {
        let expected = format!("i32[{lanes}]");
        ctx.err(SemanticError::vector_method_arg_type(
            ty_str,
            "shuffle",
            &expected,
            &ctx.pretty_type(&arg.ty),
            span,
        ));
    }
}
