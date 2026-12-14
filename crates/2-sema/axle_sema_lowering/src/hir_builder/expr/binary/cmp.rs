//! Comparison operators: `== != < <= > >=`. Result is always `Bool`.
//!
//! Equality (`==`, `!=`) is split from ordering (`<`, …) because
//! the typing rules differ — equality works on any two same-typed
//! values, ordering requires an ordered domain. Both share a HIR
//! variant.

use axle_diagnostics::Span;
use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::expr::{HirCmpBinary, HirExpr, HirExprKind};

use crate::assignability::{self, AssignContext, NumericJoin};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::thin_fn;

use super::structural;

pub(crate) fn equality(
    ctx: &mut LowerCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    match structural::through_equals(ctx, op, lhs, rhs, span) {
        structural::EqualsRewrite::Called(call) => call,
        structural::EqualsRewrite::Declined { lhs, rhs } => {
            build(ctx, op, lhs, rhs, span, Comparison::Equality)
        }
    }
}

/// `===` / `!==` — reference identity: the two operands are the same object,
/// array or handle.
///
/// Both operands must have an identity (`HirProgram::has_identity`): a
/// number, a `bool`, a `char`, a `string`, an enum, a struct, a tuple or a
/// `T[N]` is a value, and the refusal (**E0772**) points at `==`. The pair
/// must also be compatible exactly as under `==`, and what lowers is the
/// address comparison `==` already emits for two handles, so codegen needs no
/// second path.
///
/// A `User(id)` whose definition has not been registered yet reads as a
/// reference here, the same placeholder rule `aggregate_equality` documents;
/// only a definition already in the table is held to the value rule.
pub(crate) fn identity(
    ctx: &mut LowerCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    for operand in [&lhs, &rhs] {
        if !ctx.program.has_identity(&operand.ty) {
            let found = ctx.pretty_type(&operand.ty);
            ctx.err(SemanticError::identity_on_value(&found, span));
            break;
        }
    }
    let mut compared = build(ctx, op, lhs, rhs, span, Comparison::Equality);
    if let HirExprKind::CmpBinary(payload) = &mut compared.kind {
        payload.unified_ty = HirCmpBinary::identity_type();
    }
    compared
}

pub(crate) fn ordering(
    ctx: &mut LowerCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    build(ctx, op, lhs, rhs, span, Comparison::Ordering)
}

/// What the operator asks of its operands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Comparison {
    /// `==` / `!=`: the two types must meet in either flow direction.
    Equality,
    /// `<` `<=` `>` `>=`: both operands must be ordered.
    Ordering,
}

fn build(
    ctx: &mut LowerCtx,
    op: CmpOp,
    mut lhs: HirExpr,
    mut rhs: HirExpr,
    span: Span,
    comparison: Comparison,
) -> HirExpr {
    super::adopt_comparison_literal_types(&mut lhs, &mut rhs);
    // `<thin fn> == null` / `!= null`: the null literal takes the function
    // type, so the two sides meet on one type exactly as they do in a slot
    // (`null_takes_thin_fn_type`), and codegen reads the two words. Placed
    // before the equality rule, which would otherwise report a `T | null`
    // against a bare function pointer.
    thin_fn::null_takes_thin_fn_type(&mut lhs, &rhs.ty);
    thin_fn::null_takes_thin_fn_type(&mut rhs, &lhs.ty);
    // Equality works on any two compatible types; ordering requires both
    // sides to be numbers or `char`s (`is_ordered`).
    if comparison == Comparison::Ordering {
        if !is_ordered(&lhs.ty) || !is_ordered(&rhs.ty) {
            let l = ctx.pretty_type(&lhs.ty);
            let r = ctx.pretty_type(&rhs.ty);
            ctx.err(SemanticError::comparison_unordered(&l, &r, span));
        }
    } else if !ctx.is_assignable_in(&lhs.ty, &rhs.ty, AssignContext::MatchArm)
        && !ctx.is_assignable_in(&rhs.ty, &lhs.ty, AssignContext::MatchArm)
        && !nullable_inner_compatible(ctx, &lhs.ty, &rhs.ty)
    {
        // Equality is symmetric: the pair is accepted if either flow direction
        // is, so `q == null` types whichever order it is written.
        // `nullable_inner_compatible` also lets `map.get(k) != 10` through.
        let l = ctx.pretty_type(&lhs.ty);
        let r = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::equality_incompatible(&l, &r, span));
    }
    // A signed/unsigned pair is refused before the join: the comparison is
    // exactly where picking a side silently decides the answer (`-1 < 1u` is
    // false in C for this reason). The node still types `Bool`, so nothing
    // downstream cascades on it.
    if matches!(
        assignability::join_numeric(&lhs.ty, &rhs.ty),
        NumericJoin::SignednessMismatch
    ) {
        super::report_signedness_mix(ctx, &lhs.ty, &rhs.ty, span);
    }
    // Common operand type: `promote_numeric` takes the wider of a numeric pair
    // (`i32 == f64` unifies to `F64`). For a non-numeric pair the `lhs.ty`
    // fallback is deliberately INERT — only the `String` / `User(enum)` branches
    // read `unified_ty`; every other pair goes through `cmp_pointers`.
    let unified_ty =
        assignability::promote_numeric(&lhs.ty, &rhs.ty).unwrap_or_else(|| lhs.ty.clone());
    ctx.make_expr(
        span,
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            signedness: ScalarSignedness::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty,
        }),
    )
}

/// `true` when one operand is a `T | null` (over a real payload, not the
/// bare `null` literal) and the other is compatible with the payload `T`
/// under the normal numeric / assignability rules. Lets `map.get(k) != 10`
/// compare an `i64 | null` against an `i32` literal — the payload widens,
/// `null` is unequal to every concrete value (folded in by codegen). The
/// bare `null` literal (`Nullable<Unit>`) is intentionally excluded: it
/// carries no payload and is handled by the null-into-nullable rule.
fn nullable_inner_compatible(ctx: &mut LowerCtx, a: &HirType, b: &HirType) -> bool {
    let peel = |t: &HirType| match t {
        HirType::Nullable(inner) if !matches!(**inner, HirType::Unit) => Some((**inner).clone()),
        _ => None,
    };
    if let Some(inner) = peel(a) {
        if ctx.is_assignable_in(&inner, b, AssignContext::MatchArm)
            || ctx.is_assignable_in(b, &inner, AssignContext::MatchArm)
        {
            return true;
        }
    }
    if let Some(inner) = peel(b) {
        if ctx.is_assignable_in(&inner, a, AssignContext::MatchArm)
            || ctx.is_assignable_in(a, &inner, AssignContext::MatchArm)
        {
            return true;
        }
    }
    false
}

fn is_ordered(ty: &HirType) -> bool {
    // A `T | null` is ordered iff its payload is: `map.get(k) > x` reads
    // naturally, with `null` failing every ordering (codegen folds the
    // present flag in — an absent value satisfies no `<`/`>`/`==`).
    if let HirType::Nullable(inner) = ty {
        return is_ordered(inner);
    }
    // `Error` is an operand already reported. `Unit` is not: a `void` call has
    // no value, and the bare `null` literal is `Unit | null`, an address with
    // no order.
    ty.is_numeric() || matches!(ty, HirType::Char | HirType::Error)
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::HirNodeId;

    use super::*;
    use crate::hir_builder::expr::leaves::literals;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn typed(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    #[test]
    fn lt_returns_bool() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::int_literal(&mut ctx, 2, sp());
        let e = ordering(&mut ctx, CmpOp::Less, lhs, rhs, sp());
        assert_eq!(e.ty, HirType::Bool);
        assert!(matches!(
            e.kind,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                ..
            })
        ));
    }

    /// `i32 == f64` — the unified operand type is the wider `F64`,
    /// so codegen compares both sides as floats.
    #[test]
    fn test_cmp_equality_int_float_unifies_to_f64() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::float_literal(&mut ctx, 1.5, sp());
        let e = equality(&mut ctx, CmpOp::Eq, lhs, rhs, sp());
        let HirExprKind::CmpBinary(c) = e.kind else {
            panic!("expected CmpBinary");
        };
        assert_eq!(c.unified_ty, HirType::F64);
    }

    /// `String < String` is not an ordered comparison — surface
    /// `comparison_unordered`.
    #[test]
    fn test_cmp_ordering_string_operands_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::string_literal(&mut ctx, "a", sp());
        let rhs = literals::string_literal(&mut ctx, "b", sp());
        let _ = ordering(&mut ctx, CmpOp::Less, lhs, rhs, sp());
        assert!(
            !ctx.errors.is_empty(),
            "String < String must emit comparison_unordered"
        );
    }

    /// `i64 | null == 10` (the `10` an `i32`) — a `T | null` compares
    /// directly against a concrete value that widens to `T`; the nullable
    /// is peeled for the compatibility check, no diagnostic. Codegen folds
    /// the present flag in (`null` ≠ any concrete value).
    #[test]
    fn test_cmp_equality_nullable_vs_widening_literal_ok() {
        let mut ctx = LowerCtx::new();
        let lhs = typed(
            HirType::Nullable(Box::new(HirType::I64)),
            HirExprKind::IntLiteral(0),
        );
        let rhs = literals::int_literal(&mut ctx, 10, sp());
        let _ = equality(&mut ctx, CmpOp::Eq, lhs, rhs, sp());
        assert!(
            ctx.errors.is_empty(),
            "`i64 | null == <i32 literal>` must type-check (nullable peeled)"
        );
    }

    /// Ordering sees through `T | null`: `i64 | null > i32` is accepted
    /// (the payload is ordered), so `map.get(k) > x` reads directly.
    #[test]
    fn test_cmp_ordering_nullable_numeric_allowed() {
        let mut ctx = LowerCtx::new();
        let lhs = typed(
            HirType::Nullable(Box::new(HirType::I64)),
            HirExprKind::IntLiteral(0),
        );
        let rhs = literals::int_literal(&mut ctx, 5, sp());
        let _ = ordering(&mut ctx, CmpOp::Greater, lhs, rhs, sp());
        assert!(
            ctx.errors.is_empty(),
            "ordering on a `T | null` over a numeric payload must be allowed"
        );
    }

    /// `===` on two numbers: a value has no identity, so the pair is refused
    /// with the hint toward `==`.
    #[test]
    fn test_cmp_identity_on_numbers_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::int_literal(&mut ctx, 1, sp());
        let rhs = literals::int_literal(&mut ctx, 1, sp());
        let _ = identity(&mut ctx, CmpOp::Eq, lhs, rhs, sp());
        assert_eq!(ctx.errors.len(), 1, "{:?}", ctx.errors);
        assert_eq!(ctx.errors[0].code, crate::error::ErrorCode::E0772);
    }

    /// `===` on two strings compares no content: a string is a value.
    #[test]
    fn test_cmp_identity_on_strings_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = literals::string_literal(&mut ctx, "a", sp());
        let rhs = literals::string_literal(&mut ctx, "a", sp());
        let _ = identity(&mut ctx, CmpOp::NotEq, lhs, rhs, sp());
        assert_eq!(ctx.errors.len(), 1, "{:?}", ctx.errors);
        assert_eq!(ctx.errors[0].code, crate::error::ErrorCode::E0772);
    }

    /// `===` on two dynamic arrays is the address comparison `==` lowers to.
    #[test]
    fn test_cmp_identity_on_dynamic_arrays_is_accepted() {
        let mut ctx = LowerCtx::new();
        let array = || {
            typed(
                HirType::Array {
                    elem: Box::new(HirType::I32),
                    size: axle_hir_core::ty::ArraySize::Dynamic,
                },
                HirExprKind::IntLiteral(0),
            )
        };
        let e = identity(&mut ctx, CmpOp::Eq, array(), array(), sp());
        assert!(ctx.errors.is_empty(), "{:?}", ctx.errors);
        assert_eq!(e.ty, HirType::Bool);
    }

    /// `Bool == i32` — incompatible equality pair surfaces
    /// `equality_incompatible`.
    #[test]
    fn test_cmp_equality_bool_int_emits_diagnostic() {
        let mut ctx = LowerCtx::new();
        let lhs = typed(HirType::Bool, HirExprKind::BoolLiteral(true));
        let rhs = literals::int_literal(&mut ctx, 1, sp());
        let _ = equality(&mut ctx, CmpOp::Eq, lhs, rhs, sp());
        assert!(
            !ctx.errors.is_empty(),
            "Bool == i32 must emit equality_incompatible"
        );
    }

    const IN_RANGE_LITERAL: i128 = 100;
    const OUT_OF_RANGE_FOR_I8: i128 = 128;
    const EXACT_IN_F32: f64 = 0.5;
    const ROUNDED_BY_F32: f64 = 0.1;

    fn a_local(ty: HirType) -> HirExpr {
        typed(ty, HirExprKind::Local(axle_hir_core::ids::LocalId::new(0)))
    }

    fn unified_of(op: CmpOp, lhs: HirExpr, rhs: HirExpr) -> (HirType, HirType, HirType) {
        let mut ctx = LowerCtx::new();
        let e = ordering(&mut ctx, op, lhs, rhs, sp());
        let HirExprKind::CmpBinary(c) = e.kind else {
            panic!("expected CmpBinary");
        };
        (c.lhs.ty, c.rhs.ty, c.unified_ty)
    }

    /// `i8 < 100`: the literal fits, so the comparison is an `i8` one — the
    /// truth is the same as in `i32`, and every later pass sees one lane type.
    #[test]
    fn test_cmp_ordering_signed_operand_adopts_a_fitting_literal() {
        for ty in [HirType::I8, HirType::I16, HirType::I64] {
            let operand = a_local(ty.clone());
            let literal = typed(HirType::I32, HirExprKind::IntLiteral(IN_RANGE_LITERAL));
            let (lhs, rhs, unified) = unified_of(CmpOp::Less, operand, literal);
            assert_eq!((lhs, rhs, unified), (ty.clone(), ty.clone(), ty));
        }
    }

    #[test]
    fn test_cmp_ordering_literal_on_the_left_adopts_the_right_operand_type() {
        let literal = typed(HirType::I32, HirExprKind::IntLiteral(IN_RANGE_LITERAL));
        let operand = a_local(HirType::I8);
        let (lhs, _, unified) = unified_of(CmpOp::Greater, literal, operand);
        assert_eq!((lhs, unified), (HirType::I8, HirType::I8));
    }

    /// `i8 < 128` cannot be an `i8` comparison — the literal would wrap — so it
    /// keeps its promotion to `i32`.
    #[test]
    fn test_cmp_ordering_signed_operand_keeps_a_literal_it_cannot_hold() {
        let operand = a_local(HirType::I8);
        let literal = typed(HirType::I32, HirExprKind::IntLiteral(OUT_OF_RANGE_FOR_I8));
        let (_, rhs, unified) = unified_of(CmpOp::Less, operand, literal);
        assert_eq!((rhs, unified), (HirType::I32, HirType::I32));
    }

    #[test]
    fn test_cmp_ordering_f32_operand_adopts_an_exact_literal() {
        let operand = a_local(HirType::F32);
        let literal = typed(HirType::F64, HirExprKind::FloatLiteral(EXACT_IN_F32));
        let (_, rhs, unified) = unified_of(CmpOp::Less, operand, literal);
        assert_eq!((rhs, unified), (HirType::F32, HirType::F32));
    }

    /// `f32 <= 0.1` compared in `f64` is a different question from the one in
    /// `f32`, so a literal the `f32` rounds is left alone.
    #[test]
    fn test_cmp_ordering_f32_operand_keeps_a_literal_it_would_round() {
        let operand = a_local(HirType::F32);
        let literal = typed(HirType::F64, HirExprKind::FloatLiteral(ROUNDED_BY_F32));
        let (_, rhs, unified) = unified_of(CmpOp::LessEq, operand, literal);
        assert_eq!((rhs, unified), (HirType::F64, HirType::F64));
    }

    /// Two typed values never change type: only a literal adopts.
    #[test]
    fn test_cmp_ordering_two_typed_operands_keep_their_promotion() {
        let narrow = typed(
            HirType::I8,
            HirExprKind::Local(axle_hir_core::ids::LocalId::new(0)),
        );
        let wide = typed(
            HirType::I32,
            HirExprKind::Local(axle_hir_core::ids::LocalId::new(1)),
        );
        let (lhs, rhs, unified) = unified_of(CmpOp::Less, narrow, wide);
        assert_eq!(
            (lhs, rhs, unified),
            (HirType::I8, HirType::I32, HirType::I32)
        );
    }
}
