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

/// `true` when `ty` is the lane scalar of `elem` — `HirType::F32` for
/// `VectorElem::F32`, `HirType::U8` for `VectorElem::U8`.
///
/// Exact, signedness included: a `u32x4` lane is a `u32` and an `i32` is not
/// one. The projection used to answer the *bit* type, so a signed value
/// entered an unsigned vector with nothing said — the same mix E0037 refuses
/// on scalars, waved through one level down.
pub(super) fn type_matches_scalar(ty: &HirType, elem: VectorElem) -> bool {
    elem.to_hir_type() == *ty
}

/// Give a bare integer literal in lane position the lane's own type, when the
/// value fits it.
///
/// The same rule the binary operators apply, and here it needs no asymmetry:
/// a lane demands its exact type, so there is no promotion whose meaning
/// adopting could change. `u32x4(1, 2, 3, 4)` means four `u32`s, and
/// `i8x16(1, …)` means sixteen `i8`s — neither has ever meant an `i32`.
///
/// A literal that does not fit is left alone, so `u8x16(300, …)` is reported
/// against the lane type rather than silently truncated.
pub(super) fn adopt_lane_literal(arg: &mut HirExpr, elem: VectorElem) {
    let HirExprKind::IntLiteral(value) = arg.kind else {
        return;
    };
    let lane = elem.to_hir_type();
    let Some(kind) = lane.int_kind() else {
        return;
    };
    if arg.ty == lane || !kind.contains(value) {
        return;
    }
    arg.ty = lane;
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

/// Validate the `indices` argument of `Tx<L>.shuffle(v, indices)` and
/// fold it to the constant lane values the mask needs.
///
/// Returns `Some(values)` (one per lane, in order) only when the mask is
/// admissible; `None` means a diagnostic was already emitted and the
/// caller must recover with an `Error` node. `values` is what the caller
/// re-wraps into a `VectorBuiltin { op: LiteralConstruct }` mask so
/// codegen's `lower_shuffle` receives a genuine `<lanes x i32>` constant
/// instead of the raw source array (LLVM's `shufflevector` mask operand
/// must itself be a constant vector — see `axle_codegen::vector_builtins::blend`).
///
/// Two-stage check:
/// 1. Surface type: must be `i32[lanes]` (a static array of the correct
///    length). Any other type is rejected with E0716.
/// 2. Constant-ness + range: the argument must be an inline `ArrayInit`
///    literal — a variable mask (`let idx = [..]; v.shuffle(idx)`) is
///    rejected with E0716 (`vector_shuffle_index_not_const`) since
///    proving a `let`-bound array constant would require following its
///    initializer through reassignment, which sema does not track for
///    arrays. Each literal element is const-folded via
///    `int_eval::try_eval`; a value outside `[0, lanes)` is rejected
///    with E0716 (`vector_shuffle_index_out_of_range`), and a
///    non-const-foldable element is rejected the same way
///    (`vector_shuffle_index_not_const`).
pub(super) fn check_shuffle_indices_arg(
    ctx: &mut LowerCtx,
    arg: &HirExpr,
    shape: VectorShape,
    span: Span,
) -> Option<Vec<i128>> {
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
        return None;
    }
    // The mask must be an inline array literal: only that shape lets us
    // const-fold every lane here and materialise the constant vector
    // codegen's `shufflevector` requires. A variable of the right array
    // type reaches here as any other `HirExprKind` (`Local`, a field
    // access, …) — reject it with the same "must be constant" diagnostic
    // used for a non-foldable literal element.
    let Some(elems) = (match &arg.kind {
        HirExprKind::ArrayInit(elems) => Some(elems),
        _ => None,
    }) else {
        ctx.err(SemanticError::vector_shuffle_index_not_const(
            &shape.name(),
            span,
        ));
        return None;
    };
    // `lower_shuffle` emits `shufflevector(v, undef, mask)` — a mono-vector
    // lane permute, so the only sound indices are `v`'s own lanes `[0, lanes)`.
    // An index in `[lanes, 2*lanes)` would select the `undef` second operand
    // and silently yield a poison lane.
    let valid_hi = shape.lanes as i128;
    let mut all_ok = true;
    let mut values = Vec::with_capacity(elems.len());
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
