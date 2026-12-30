//! `x = v`, `x++`, `++x`, `x--`, `--x` — and the wiring for the `op=`
//! family, which lives in [`compound`].
//!
//! Each builds on [`lvalue::convert`](super::lvalue::convert) to lower the
//! target, then emits the matching HIR variant. The `op=` families live in
//! [`compound`]; what stays here is the plain `=` and the increments.
//!
//! A plain `=` whose value re-spells its own indexed target
//! (`a[e] = a[e] OP v`) is that same read-modify-write written out
//! long-hand; [`assign`] hands it to [`rmw::fold`], which rebuilds it as
//! the very same [`HirCompoundExpr`] so codegen evaluates `e`, its bounds
//! guard and its address once. The conditions that make the rebuild
//! invisible — and the shapes it must decline, starting with a
//! side-effecting index — are stated in that module.

use axle_diagnostics::Span;
use axle_hir_core::ops::IncDecOp;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArithOverflow, OverflowSafety};

use axle_ast::expression::Expression as AstExpression;
use axle_hir::expr::{
    HirAssignExpr, HirCompoundExpr, HirExpr, HirExprKind, HirIncDecExpr, HirLValue,
};

use super::coerce::{into_slot, slot_fit};
use super::{convert_expression, lvalue};
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

mod bounded_slot;
mod classify;
mod compound;
mod narrowing;
mod rmw;
pub(crate) use compound::lower as compound;
use narrowing::invalidate_narrowing;

pub(crate) fn assign(
    ctx: &mut LowerCtx,
    target: &AstExpression,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    let lv = lvalue::convert(ctx, target);
    // Upstream already diagnosed an invalid target — its type maps to
    // `Unit`, which would spuriously fail the assignability gate below
    // and stack a second diagnostic on the same span.
    if matches!(lv, HirLValue::Error) {
        let _ = convert_expression(ctx, value);
        return ctx.make_error(span, HirType::Error);
    }
    // The expression type of an assignment is the *target* type,
    // not the RHS: `int_field = 42` where `int_field: i64` must
    // surface as `i64`, not the `i32` of the literal.
    let lv_ty = lvalue_type(ctx, &lv);
    // A store of an inline `T[N]` into a dynamic `T[]` slot must carry the
    // `[capacity|length]` header its free / bounds-check assume — otherwise
    // `FreeArray` frees `ptr - 16` on a headerless (often stack-promoted, thus
    // dangling) buffer, corrupting the heap. Route the constructor through the
    // headered heap path so its layout matches `new T[n]`.
    let mut rhs = lower_rhs_for_slot(ctx, value, &lv_ty);
    // The same door a `let` and an argument go through: a header-less value
    // stored into a trait slot is boxed, and a named function stored into a thin
    // `extern "C"` slot (`wc.lpfnWndProc = windowProc`) takes that shape. Either
    // stands in for the assignability check.
    let fit = slot_fit::fit_to_declared_slot(ctx, &mut rhs, &lv_ty);
    if !fit.settles_assignability() {
        check_assignable(ctx, &rhs.ty, &lv_ty, span);
    }
    invalidate_narrowing(ctx, &lv, Some(&rhs));
    // `a[e] = a[e] OP v` spells the place twice; rebuilding it as the `Compound`
    // node `a[e] OP= v` produces makes codegen evaluate, guard and address `e`
    // once. Every gate above already ran on the unfolded shape, so the rebuild
    // changes no diagnostic — when that equivalence holds is `rmw`'s subject.
    if let Some(op) = rmw::fold(&lv, &lv_ty, &mut rhs) {
        return ctx.make_expr(
            span,
            lv_ty,
            HirExprKind::Compound(HirCompoundExpr {
                op,
                target: lv,
                value: Box::new(rhs),
                // `rmw::fold` admits the exact operators only.
                exactness: OverflowSafety::of(ArithOverflow::Exact),
            }),
        );
    }
    ctx.make_expr(
        span,
        lv_ty,
        HirExprKind::Assign(HirAssignExpr {
            target: lv,
            value: Box::new(rhs),
        }),
    )
}

/// Lower an assignment RHS, honouring the target slot's storage contract.
///
/// One line, and that is the point: an assignment's target is a declared slot
/// like any other, so it lowers through the function an annotated `let` and a
/// struct literal's field already go through. The dynamic-`T[]` rule — a
/// literal array stored into such a slot must carry the `[capacity|length]`
/// header its free and bounds check read — lives in [`into_slot`] alone. Two
/// copies of that rule are two answers: one covering both array shapes and
/// one covering only `[e0, …]` leaves `i32[4](7)` into a struct field
/// headerless, and its store an internal codegen error.
///
/// A `let` whose binding is re-bound later in the body reaches here too, for
/// the same reason a field does: refusing to narrow its slot leaves it a
/// dynamic `T[]`, and the value it is initialised with has to be a buffer with
/// the header that slot's free and bounds check read.
pub(in crate::hir_builder) fn lower_rhs_for_slot(
    ctx: &mut LowerCtx,
    value: &AstExpression,
    lv_ty: &HirType,
) -> HirExpr {
    into_slot::lower_into_slot(ctx, value, Some(lv_ty), into_slot::SlotKind::Place)
}

/// Assignability gate shared by every assignment family (plain `=`,
/// arithmetic `+=`, bitwise `|=`, logical `&&=`): emit
/// `assignment_type_mismatch` when `found` cannot flow into a `target`
/// slot. Kept in one place so the rule, the context, and the diagnostic
/// never drift between the four families.
///
/// The context is [`AssignContext::VariableInit`] on purpose: an
/// initialisation and a reassignment share the same coercion rules in
/// Axle (the slot type is already fixed; the value must fit it — strict
/// integer widening, `f32`→`f64`, pointer-wrapper peel, static→dynamic
/// array, nullable widening). There is no distinct "reassignment"
/// coercion, so `VariableInit` is the single init/reassign context.
fn check_assignable(ctx: &mut LowerCtx, found: &HirType, target: &HirType, span: Span) {
    if !ctx.is_assignable_in(found, target, AssignContext::VariableInit) {
        let refusal = ctx.slot_mismatch(found, target, span, |found_p, target_p| {
            SemanticError::assignment_type_mismatch(found_p, target_p, span)
        });
        ctx.err(refusal);
    }
}

pub(crate) fn inc_dec(
    ctx: &mut LowerCtx,
    target: &AstExpression,
    op: IncDecOp,
    span: Span,
) -> HirExpr {
    let lv = lvalue::convert(ctx, target);
    // Upstream already diagnosed an invalid target (its lvalue-type
    // maps to `Unit`, which is non-numeric). Short-circuit before the
    // numeric gate so `++undefined` surfaces exactly one diagnostic —
    // mirroring `assign` / `compound`.
    if matches!(lv, HirLValue::Error) {
        return ctx.make_error(span, HirType::Error);
    }
    // A step stores with no window check, so a bounded slot refuses it.
    if let Some(refusal) = bounded_slot::refuse_step(ctx, &lv, span) {
        return refusal;
    }
    let ty = lvalue_type(ctx, &lv);
    // Reject non-numeric operands. `Error` is the post-error
    // placeholder — a diagnostic was already emitted upstream, so
    // skip the redundant message. Anything else that isn't an
    // integer or float surfaces a typed E0001.
    if !matches!(ty, HirType::Error) && !ty.is_numeric() {
        let found = ctx.pretty_type(&ty);
        ctx.err(SemanticError::inc_dec_non_numeric(&found, span));
    }
    // No null-producing value (`None`); the type-narrowing drop is a no-op
    // for the numeric target but keeps the reassignment policy uniform.
    invalidate_narrowing(ctx, &lv, None);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::IncDec(HirIncDecExpr {
            target: lv,
            op,
            exactness: OverflowSafety::of(ArithOverflow::Exact),
        }),
    )
}

/// Walk a [`HirLValue`] to its type, so `assign` / `compound` /
/// `inc_dec` type the result expression from the target rather than a
/// hardcoded `I32`.
///
/// `Index` peels the pointer/array wrappers (`HeapOwned` / `HeapShared`
/// / `Borrow` / `Array` / `ArenaRef`) to reach the element type.
/// Unknown `Local` / `Param` IDs and a missed field layout fall back to
/// `Error`: the placeholder is absorbed by every check, where `Unit` would be
/// a real `void` that silently types the assignment.
pub(crate) fn lvalue_type(ctx: &LowerCtx, lv: &HirLValue) -> HirType {
    match lv {
        HirLValue::Local(id) => ctx
            .fn_ctx
            .scope
            .type_of_local(*id)
            .unwrap_or(HirType::Error),
        HirLValue::Param(id) => ctx
            .fn_ctx
            .scope
            .type_of_param(*id)
            .unwrap_or(HirType::Error),
        HirLValue::Field { origin, index, .. } => {
            let looked = ctx
                .naming
                .sigs
                .field_layouts
                .get(origin)
                .and_then(|layout| layout.get(*index as usize))
                .map(|entry| entry.ty.clone());
            // `access::lookup_field` validated this field before the
            // `HirLValue::Field` was built, so on well-formed HIR the layout
            // lookup cannot miss — pin that in debug. The `Error` fallback
            // keeps release from typing the store as a real `void`.
            debug_assert!(
                looked.is_some(),
                "lvalue_type: Field layout lookup missed a field access already \
                 validated by access::lookup_field"
            );
            looked.unwrap_or(HirType::Error)
        }
        // Index / Deref both peel the receiver and agree on a typed `ptr<T>`:
        // `p[i] = v` resolves its slot as `*p = v` does — load-bearing, since a
        // peeler that missed `Ptr` resolved an index write to `Unit`, absorbed
        // silently into codegen. The `unwrap_or` residue is a post-error only:
        // an unpeelable receiver was already diagnosed upstream.
        HirLValue::Index { receiver, .. } => receiver
            .ty
            .peel_indexable()
            .cloned()
            .unwrap_or(HirType::Unit),
        HirLValue::Deref(inner) => inner.ty.peel_pointer().cloned().unwrap_or(HirType::Unit),
        HirLValue::Error => HirType::Unit,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::LocalId;
    use axle_hir_core::ops::{ArithOp, BitOp, CompoundOp};
    use axle_hir_core::ty::{ArraySize, HirType};

    use axle_ast::declaration::Mutability;
    use axle_ast::expression::BinaryOp as AstBinaryOp;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    use super::*;
    use crate::error::ErrorCode;
    use crate::hir_builder::scope::{Symbol, SymbolKind};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    fn ident(name: &str) -> Expression {
        Expression::new(
            ExpressionKind::Identifier(name.into()),
            sp(),
            NodeId::new(0),
        )
    }

    #[test]
    fn test_lvalue_type_unknown_local_is_the_error_placeholder_not_void() {
        let ctx = LowerCtx::new();
        let ty = lvalue_type(&ctx, &HirLValue::Local(LocalId::new(99)));
        assert_eq!(ty, HirType::Error);
    }

    fn declare(ctx: &mut LowerCtx, name: &str, id: u32, ty: HirType) {
        ctx.fn_ctx.scope.declare(
            name.into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(id)),
                ty,
                mutability: Mutability::Mutable,
            },
        );
    }

    #[test]
    fn plain_assign_of_int_literal_to_local() {
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = assign(&mut ctx, &ident("x"), &int(42), sp());
        assert_eq!(e.ty, HirType::I32);
        let HirExprKind::Assign(a) = e.kind else {
            panic!();
        };
        assert!(matches!(a.target, HirLValue::Local(id) if id == LocalId::new(1)));
    }

    #[test]
    fn arith_compound_produces_compound_variant() {
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = compound(&mut ctx, &ident("x"), &AstBinaryOp::Add, &int(1), sp());
        let HirExprKind::Compound(c) = e.kind else {
            panic!();
        };
        assert_eq!(c.op, CompoundOp::Arith(ArithOp::Add));
    }

    #[test]
    fn bit_compound_emits_compound_variant_no_double_eval() {
        // `x |= 1` must lower to one `Compound { op: Bit(Or) }` node, not
        // `Assign(target = BitBinary(read(target), rhs))` — that would re-walk
        // the target and (for `arr[f()] |= 1`) call side-effecting
        // subexpressions twice. Codegen's `compound` resolves the lvalue once.
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = compound(&mut ctx, &ident("x"), &AstBinaryOp::BitOr, &int(1), sp());
        let HirExprKind::Compound(c) = e.kind else {
            panic!("expected Compound, got {:?}", e.kind);
        };
        assert_eq!(c.op, CompoundOp::Bit(BitOp::Or));
        assert!(matches!(c.target, HirLValue::Local(id) if id == LocalId::new(1)));
    }

    #[test]
    fn float_compound_bit_emits_e0001() {
        // `f &= g` on `f : f64` must be rejected with the same E0001
        // the stand-alone `f & g` raises — the compound path does not
        // short-circuit the integrity gate, so codegen's `apply_bit_op`
        // (which assumes integer operands) is never reached.
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "f", 1, HirType::F64);
        declare(&mut ctx, "g", 2, HirType::F64);
        let _ = compound(
            &mut ctx,
            &ident("f"),
            &AstBinaryOp::BitAnd,
            &ident("g"),
            sp(),
        );
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            codes.contains(&ErrorCode::E0001),
            "expected E0001 for `f64 &= f64`, got {:?}",
            codes
        );
    }

    #[test]
    fn int_compound_bit_is_accepted() {
        // The integrity gate must not reject a legal integer compound
        // bit — `n |= 1` on `n : i32` stays a clean `Compound { Bit }`.
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "n", 1, HirType::I32);
        let e = compound(&mut ctx, &ident("n"), &AstBinaryOp::BitOr, &int(1), sp());
        assert!(matches!(e.kind, HirExprKind::Compound(_)));
        let codes: Vec<_> = ctx.errors.iter().map(|e| e.code).collect();
        assert!(
            !codes.contains(&ErrorCode::E0001),
            "a legal integer compound bit must not emit E0001, got {:?}",
            codes
        );
    }

    #[test]
    fn assign_to_undefined_variable_emits_single_diagnostic() {
        // An undefined target yields `HirLValue::Error`, whose lvalue-type maps
        // to `Unit`: without the short-circuit the `Unit` would also fail the
        // assignability gate and stack a spurious `assignment_type_mismatch` on
        // the real `undefined_variable`. Exactly one diagnostic must surface.
        let mut ctx = LowerCtx::new();
        let e = assign(&mut ctx, &ident("missing"), &int(42), sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(
            ctx.errors.len(),
            1,
            "undefined-target assign must not stack a second diagnostic"
        );
    }

    #[test]
    fn compound_to_undefined_variable_emits_single_diagnostic() {
        let mut ctx = LowerCtx::new();
        let e = compound(
            &mut ctx,
            &ident("missing"),
            &AstBinaryOp::Add,
            &int(1),
            sp(),
        );
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(
            ctx.errors.len(),
            1,
            "undefined-target compound must not stack a second diagnostic"
        );
    }

    #[test]
    fn compound_with_unclassified_operator_emits_diagnostic_not_mute_error() {
        // `compound` only ever receives arith / bit / logical operators
        // from the parser. Feeding it a comparison op (`Eq`) — which none
        // of the three `classify_*` tables recognise — simulates a
        // parser↔sema desync. The fallback must surface a diagnostic, not
        // return a silent `HirExpr::Error` that masks the fault.
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = compound(&mut ctx, &ident("x"), &AstBinaryOp::Eq, &int(1), sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        let codes: Vec<_> = ctx.errors.iter().map(|err| err.code).collect();
        assert!(
            codes.contains(&ErrorCode::E0001),
            "an unclassified compound operator must emit a diagnostic, got {:?}",
            codes
        );
    }

    fn index_of(object: Expression, index: Expression) -> Expression {
        Expression::new(
            ExpressionKind::IndexAccess {
                object: Box::new(object),
                index: Box::new(index),
            },
            sp(),
            NodeId::new(0),
        )
    }

    #[test]
    fn logical_compound_on_pure_local_lowers_to_assign_of_logic_binary() {
        // `a &&= b` on a pure `bool` local desugars to
        // `Assign(a, a && b)` — an `Assign` wrapping a `LogicBinary`,
        // never a `Compound` (an RMW would defeat the short-circuit).
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "a", 1, HirType::Bool);
        declare(&mut ctx, "b", 2, HirType::Bool);
        let e = compound(&mut ctx, &ident("a"), &AstBinaryOp::And, &ident("b"), sp());
        let HirExprKind::Assign(assign) = e.kind else {
            panic!("expected Assign, got {:?}", e.kind);
        };
        assert!(matches!(
            *assign.value,
            HirExpr {
                kind: HirExprKind::LogicBinary(_),
                ..
            }
        ));
        assert!(ctx.errors.is_empty(), "a pure `&&=` must not error");
    }

    #[test]
    fn logical_compound_on_index_target_rejected_as_impure() {
        // `arr[0] &&= b` targets an `Index` lvalue whose index could run
        // user code; the `a = a OP b` desugar would evaluate it twice, so
        // the impure target is rejected with a typed diagnostic.
        let mut ctx = LowerCtx::new();
        declare(
            &mut ctx,
            "arr",
            1,
            HirType::Array {
                elem: Box::new(HirType::Bool),
                size: ArraySize::Static(4),
            },
        );
        declare(&mut ctx, "b", 2, HirType::Bool);
        let target = index_of(ident("arr"), int(0));
        let e = compound(&mut ctx, &target, &AstBinaryOp::And, &ident("b"), sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert!(
            !ctx.errors.is_empty(),
            "an impure `&&=` target must emit a diagnostic"
        );
    }

    #[test]
    fn inc_dec_on_non_numeric_emits_diagnostic() {
        // `++s` on `s : String` is non-numeric — a single typed E0001.
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "s", 1, HirType::String);
        let _ = inc_dec(&mut ctx, &ident("s"), IncDecOp::PreInc, sp());
        let codes: Vec<_> = ctx.errors.iter().map(|err| err.code).collect();
        assert!(
            codes.contains(&ErrorCode::E0001),
            "non-numeric inc/dec must emit E0001, got {:?}",
            codes
        );
    }

    #[test]
    fn inc_dec_to_undefined_variable_emits_single_diagnostic() {
        // `++missing` yields `HirLValue::Error`; the short-circuit keeps
        // it to exactly the one `undefined_variable` diagnostic, never
        // stacking a redundant `inc_dec_non_numeric` on the same span.
        let mut ctx = LowerCtx::new();
        let e = inc_dec(&mut ctx, &ident("missing"), IncDecOp::PostInc, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(
            ctx.errors.len(),
            1,
            "undefined-target inc/dec must not stack a second diagnostic"
        );
    }

    #[test]
    fn inc_dec_carries_op_flag() {
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = inc_dec(&mut ctx, &ident("x"), IncDecOp::PostInc, sp());
        let HirExprKind::IncDec(d) = e.kind else {
            panic!();
        };
        assert_eq!(d.op, IncDecOp::PostInc);
    }
}
