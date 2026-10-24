//! Comparison operators: `== != < <= > >=`. Result is always `Bool`.
//!
//! Equality (`==`, `!=`) is split from ordering (`<`, …) because
//! the typing rules differ — equality works on any two same-typed
//! values, ordering requires an ordered domain. Both share a HIR
//! variant.

use axle_diagnostics::Span;
use axle_hir::{CmpOp, HirCmpBinary, HirExpr, HirExprKind, HirType, ScalarSignedness};

use crate::assignability::{self, AssignContext, NumericJoin};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::literals;
use crate::hir_builder::expr::thin_fn;

pub(crate) fn equality(
    ctx: &mut LowerCtx,
    op: CmpOp,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    build(ctx, op, lhs, rhs, span, Comparison::Equality)
}

/// `===` — equality of two operands of the **same** type, with nothing
/// converted to bring them together.
///
/// `==` converts: it widens an `i32` to an `i64`, floats a `T | null` against
/// a concrete payload, and joins two numerics at the wider of the two. That is
/// what a comparison usually wants, and it is also how `count == 0` answers
/// `true` for a `count` that no `i32` can hold. `===` is the spelling that
/// refuses to do it: a pair whose two sides are not the same type is **E0772**
/// rather than being answered after a conversion the reader cannot see. It is
/// the one comparison that cannot surprise.
///
/// A literal is not a conversion: `255` has no type of its own, so an untyped
/// integer takes its counterpart's width here exactly as it does in an argument
/// slot (`n === 0` on an `i64`). Equality computes nothing from its operands —
/// unlike `+`, where adopting the literal would change the arithmetic — so the
/// adoption is unconditional.
///
/// What the pair means is `==`'s answer for that same type: two `string`s by
/// content, a class by its address, an enum by its tag. A shape no comparison
/// lowering consumes is the same **E0761** the same pair written `==` earns —
/// `===` narrows which *types* may meet, not which values may be compared.
/// The `build` below still runs, so the node types `Bool` and nothing
/// downstream cascades on the refusal.
pub(crate) fn strict_equality(
    ctx: &mut LowerCtx,
    lhs: HirExpr,
    rhs: HirExpr,
    span: Span,
) -> HirExpr {
    let mut lhs = lhs;
    let mut rhs = rhs;
    literals::adopt_literal_type(&mut lhs, &rhs.ty);
    literals::adopt_literal_type(&mut rhs, &lhs.ty);
    // An already-errored operand has its own diagnostic filed; a second one on
    // the same mistake would name this operator as the cause.
    let reported = matches!(lhs.ty, HirType::Error) || matches!(rhs.ty, HirType::Error);
    if lhs.ty != rhs.ty && !reported {
        let l = ctx.pretty_type(&lhs.ty);
        let r = ctx.pretty_type(&rhs.ty);
        ctx.err(SemanticError::strict_equality_requires_same_type(
            &l, &r, span,
        ));
    }
    build(ctx, CmpOp::Eq, lhs, rhs, span, Comparison::Equality)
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
    super::adopt_unsigned_literal_type(&mut lhs, &mut rhs);
    // `<thin fn> == null` / `!= null`: the null literal takes the function
    // type, so the two sides meet on one type exactly as they do in a slot
    // (`null_takes_thin_fn_type`), and codegen reads the two words. Placed
    // before the equality rule, which would otherwise report a `T | null`
    // against a bare function pointer.
    thin_fn::null_takes_thin_fn_type(&mut lhs, &rhs.ty);
    thin_fn::null_takes_thin_fn_type(&mut rhs, &lhs.ty);
    // Equality works on any two compatible types; ordering requires
    // both sides to be numeric. User↔User is accepted as "trust
    // sema", Unit is already-errored.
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
    ty.is_numeric() || matches!(ty, HirType::Char | HirType::Unit)
}

#[cfg(test)]
mod tests {
    use axle_hir::HirNodeId;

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
}
