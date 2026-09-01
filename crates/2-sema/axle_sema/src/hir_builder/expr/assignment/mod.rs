//! `x = v`, `x += v`, `x |= v`, `x &&= v`, `x++`, `++x`, `x--`, `--x`.
//!
//! Each builds on [`lvalue::convert`](super::lvalue::convert) to
//! lower the target, then emits the matching HIR variant. Compound
//! assignment supports three families: arithmetic (`+=`, `-=`, `*=`,
//! `/=`, `%=`) and bitwise (`|=`, `&=`, `^=`, `<<=`, `>>=`) share the
//! [`HirCompoundExpr`] read-modify-write variant so codegen evaluates
//! the target's index / field path exactly once; the short-circuit
//! family (`&&=`, `||=`, `??=`) instead desugars to
//! `Assign(target, target OP value)` — RMW would defeat the
//! short-circuit — and is therefore gated to side-effect-free targets
//! (see [`logical_compound`]). The AST value expression is walked once.
//!
//! A plain `=` whose value re-spells its own indexed target
//! (`a[e] = a[e] OP v`) is that same read-modify-write written out
//! long-hand; [`assign`] hands it to [`rmw::fold`], which rebuilds it as
//! the very same [`HirCompoundExpr`] so codegen evaluates `e`, its bounds
//! guard and its address once. The conditions that make the rebuild
//! invisible — and the shapes it must decline, starting with a
//! side-effecting index — are stated in that module.

use super::coerce::into_slot;
use super::convert_expression;
use super::logic_binary;
use super::lvalue;
use super::mem::collections::{array_init_with_target, array_repeat_headered};
use super::thin_fn;
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{
    BitOp, CompoundOp, HirAssignExpr, HirCompoundExpr, HirExpr, HirExprKind, HirIncDecExpr,
    HirLValue, HirType, IncDecOp, LogicOp, PlaceRef,
};

mod classify;
mod narrowing;
mod rmw;
use classify::{classify_arith, classify_bit, classify_logical, LogicalCompound};
use narrowing::{invalidate_narrowing, invalidate_null_narrowing, invalidate_type_narrowing};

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
        return ctx.make_error(span, HirType::Unit);
    }
    // The expression type of an assignment is the *target* type,
    // not the RHS: `int_field = 42` where `int_field: i64` must
    // surface as `i64`, not the `i32` of the literal.
    let lv_ty = lvalue_type(ctx, &lv);
    // A store of an inline `T[N]` into a dynamic `T[]` slot (a class
    // field, or any place whose free / bounds-check assume the
    // `[capacity|length]` header) must carry that header — otherwise the
    // field's `FreeArray` frees `ptr - 16` on a headerless (often
    // stack-promoted, thus also dangling) buffer, corrupting the heap.
    // Route the constructor through the headered heap path so its layout
    // matches `malloc<T>(n)`.
    let mut rhs = lower_rhs_for_slot(ctx, value, &lv_ty);
    // A named function stored into a thin `extern "C"` slot takes that
    // shape, for the reason the declaration path and the argument path take
    // it: the two types differ by exactly the ABI, so the ordinary rule
    // would report a mismatch instead of the reason a degradation was
    // refused. This is the store half — `wc.lpfnWndProc = windowProc` — and
    // it stands in for the check either way, `Adopted` because the types now
    // agree and `Refused` because a diagnostic naming the real cause has
    // already been pushed.
    let thin = !matches!(
        thin_fn::adopt_thin_fn_type(ctx, &mut rhs, &lv_ty),
        thin_fn::Adoption::NotApplicable
    );
    if !thin {
        check_assignable(ctx, &rhs.ty, &lv_ty, span);
    }
    invalidate_narrowing(ctx, &lv, Some(&rhs));
    // `a[e] = a[e] OP v` is a read-modify-write the source spells with the
    // place written out twice. Rebuilding it as the `Compound` variant —
    // the same node `a[e] OP= v` produces — is what makes codegen evaluate
    // `e` once, guard once and address once. Every gate above has already
    // run on the unfolded shape, so the rebuild changes no diagnostic; the
    // conditions under which it is observationally identical are the
    // subject of `rmw`.
    if let Some(op) = rmw::fold(&lv, &lv_ty, &mut rhs) {
        return ctx.make_expr(
            span,
            lv_ty,
            HirExprKind::Compound(HirCompoundExpr {
                op,
                target: lv,
                value: Box::new(rhs),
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

/// Lower an assignment RHS, honouring the target slot's storage
/// contract. The special case is an inline array literal flowing into a
/// dynamic `T[]` slot (`Array { size: Dynamic, .. }`), whose free /
/// bounds-check assume a `[capacity|length]` header the headerless inline
/// forms do not carry:
///
/// - `T[N]` / `T[N](v)` (AST `ArrayRepeat`) → the heap-with-header
///   constructor (`array_repeat_headered`);
/// - `[e0, …]` (AST `ArrayInit`) → `array_init_with_target` in dynamic
///   mode, which builds a headered heap buffer for a scalar / trait
///   element and a `malloc<T>(N)` + per-slot-store desugar for an owning
///   element (`Shared<U>`, an owned class, an owned `string`).
///
/// Every other RHS lowers through the ordinary path.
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
    use axle_ast::expression::ExpressionKind as AstExprKind;
    if let HirType::Array {
        size: axle_hir::ArraySize::Dynamic,
        elem,
    } = lv_ty
    {
        // A literal array stored into a dynamic slot must carry the
        // `[capacity|length]` header that slot's `free` and bounds check
        // assume — the headerless inline form would be freed at `ptr - 16`.
        let target_elem = Some(elem.as_ref());
        match &value.kind {
            AstExprKind::ArrayRepeat { value: v, count } => {
                return array_repeat_headered(ctx, v, count, target_elem, value.span);
            }
            AstExprKind::ArrayInit(elems) => {
                return array_init_with_target(ctx, elems, target_elem, true, value.span);
            }
            _ => {}
        }
    }
    // Everything else is lowered the way every other declared slot lowers
    // its value — the same function an annotated `let` and a struct
    // literal's field go through. Without it `bytes[i] = 65` on a `u8[]`
    // takes the literal's own default width and is refused for a mismatch
    // the author never wrote.
    into_slot::lower_into_slot(ctx, value, Some(lv_ty))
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
        let found_p = ctx.pretty_type(found);
        let target_p = ctx.pretty_type(target);
        ctx.err(SemanticError::assignment_type_mismatch(
            &found_p, &target_p, span,
        ));
    }
}

pub(crate) fn compound(
    ctx: &mut LowerCtx,
    target: &AstExpression,
    op: &AstBinaryOp,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    let lv = lvalue::convert(ctx, target);
    let rhs = convert_expression(ctx, value);

    // Upstream already diagnosed an invalid target. Its type maps to
    // `Unit`, which the arith / bit assignability gates below would
    // misread as a mismatch and report a spurious second diagnostic.
    if matches!(lv, HirLValue::Error) {
        return ctx.make_error(span, HirType::Unit);
    }

    if let Some(arith) = classify_arith(op) {
        // Same target-type rule as plain `assign` — `x += y`
        // reports `x`'s type, not `y`'s.
        let ty = lvalue_type(ctx, &lv);
        // Mirror `assign`'s assignability gate so e.g. `s += 42`
        // where `s : String` is rejected.
        check_assignable(ctx, &rhs.ty, &ty, span);
        invalidate_narrowing(ctx, &lv, Some(&rhs));
        return ctx.make_expr(
            span,
            ty,
            HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Arith(arith),
                target: lv,
                value: Box::new(rhs),
            }),
        );
    }

    if let Some(bit) = classify_bit(op) {
        // Bitwise compound (`x |= v`, `x &= v`, …): emit a real
        // `Compound` variant rather than desugaring to
        // `Assign(BitBinary(read(target), rhs))`. The desugar form
        // re-evaluated any side-effecting subexpression in the target
        // (e.g. `arr[f()] |= 1` would call `f()` twice — once for the
        // read, once for the write).
        let ty = lvalue_type(ctx, &lv);
        // Mirror the stand-alone bitwise operator's integrity gate
        // (`binary::bit::check`): both the target and the RHS must be
        // integer. A float / bool compound bit (`f &= g`, `b ^= c`) is
        // rejected here with the same E0001 so codegen's `apply_bit_op`
        // (which assumes `into_int_value()`) is never reached on a
        // non-integer operand. Already-errored subtrees (`Unit` /
        // `Error`) pass through without a duplicate diagnostic.
        if !(ty.is_integer() || ty.is_deferred()) || !(rhs.ty.is_integer() || rhs.ty.is_deferred())
        {
            let lv_p = ctx.pretty_type(&ty);
            let rhs_p = ctx.pretty_type(&rhs.ty);
            ctx.err(SemanticError::bitwise_non_integer(&lv_p, &rhs_p, span));
        }
        // A shift count is not assigned into the slot — `x >>= n` shifts by
        // `n`, it does not store it — so it is exempt from the assignability
        // gate exactly as `x >> n` is exempt from the join. Without the
        // exemption `c >>= 1` on a `u32` reports "cannot assign i32 to a slot
        // of type u32", about a value that never reaches the slot.
        //
        // `& | ^` do combine with the slot's value, so they keep the gate.
        if !matches!(bit, BitOp::Shl | BitOp::Shr | BitOp::Ushr) {
            check_assignable(ctx, &rhs.ty, &ty, span);
        }
        invalidate_narrowing(ctx, &lv, Some(&rhs));
        return ctx.make_expr(
            span,
            ty,
            HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Bit(bit),
                target: lv,
                value: Box::new(rhs),
            }),
        );
    }

    if let Some(logical) = classify_logical(op) {
        return logical_compound(ctx, lv, logical, target, value, span);
    }

    // An operator the three `classify_*` tables don't recognise is a
    // parser↔sema drift: `compound_to_binary_op` only ever produces
    // operators those tables cover. Diagnose the desync rather than
    // returning a mute `HirExpr::Error` that would swallow the fault
    // and surface as an unexplained downstream cascade.
    ctx.err(SemanticError::invalid_compound_operator(span));
    ctx.make_error(span, HirType::Unit)
}

/// `a &&= b` / `a ||= b` / `a ??= b` — short-circuit compounds.
///
/// Unlike the arith / bit families these cannot ride
/// `HirCompoundExpr`: a read-modify-write always evaluates the RHS,
/// but the whole point of the logical forms is that `b` runs only
/// when the assignment actually happens. The lowering reuses the
/// canonical short-circuit binaries instead — `a = a && b` shape —
/// with the target read converted independently of the write lvalue.
///
/// Reading the target twice (once as the binary's LHS, once as the
/// assignment address) is sound only when the target has no
/// side-effecting subexpression, so the form is gated to plain
/// variables and field chains; an `Index` / `Deref` target (whose
/// receiver or index could call) is rejected with a typed hint.
fn logical_compound(
    ctx: &mut LowerCtx,
    lv: HirLValue,
    op: LogicalCompound,
    target: &AstExpression,
    value: &AstExpression,
    span: Span,
) -> HirExpr {
    // `lv` is guaranteed non-`Error` here: `compound` short-circuits on
    // `HirLValue::Error` before routing into this path, so no second
    // diagnostic can stack on an already-diagnosed target.
    let ty = lvalue_type(ctx, &lv);
    if !lvalue_is_pure(&lv) {
        ctx.err(SemanticError::logical_compound_target_impure(span));
        return ctx.make_error(span, HirType::Unit);
    }

    // Pure target ⇒ re-converting the AST read is observationally a
    // single evaluation. The canonical binary checkers own the typing
    // rules (bool operands for `&&` / `||`, nullable peel for `??`)
    // and produce the short-circuiting HIR shape codegen already
    // lowers.
    let read = convert_expression(ctx, target);
    let rhs = convert_expression(ctx, value);
    let combined = match op {
        LogicalCompound::And => logic_binary::check(ctx, LogicOp::And, read, rhs, span),
        LogicalCompound::Or => logic_binary::check(ctx, LogicOp::Or, read, rhs, span),
        LogicalCompound::Coalesce => super::check_null_coalesce(ctx, read, rhs, span),
    };

    check_assignable(ctx, &combined.ty, &ty, span);
    invalidate_null_narrowing(ctx, &lv, &combined);
    invalidate_type_narrowing(ctx, &lv);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Assign(HirAssignExpr {
            target: lv,
            value: Box::new(combined),
        }),
    )
}

/// `true` when re-evaluating the lvalue's read form cannot observe a
/// side effect: a plain binding, or a field chain whose every link is
/// a binding / `self` / another field. An `Index` / `Deref` link (or
/// any other expression kind in the chain) may run user code, so the
/// `a = a OP b` desugar would execute it twice.
fn lvalue_is_pure(lv: &HirLValue) -> bool {
    match lv {
        HirLValue::Local(_) | HirLValue::Param(_) => true,
        HirLValue::Field { receiver, .. } => receiver.as_place().is_some_and(expr_is_pure_chain),
        HirLValue::Index { .. } | HirLValue::Deref(_) | HirLValue::Error => false,
    }
}

fn expr_is_pure_chain(place: PlaceRef) -> bool {
    match place {
        PlaceRef::Local(_) | PlaceRef::Param(_) | PlaceRef::SelfExpr => true,
        PlaceRef::Field(f) => f.receiver.as_place().is_some_and(expr_is_pure_chain),
        _ => false,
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
        return ctx.make_error(span, HirType::Unit);
    }
    let ty = lvalue_type(ctx, &lv);
    // Reject non-numeric operands. `Error` is the post-error
    // placeholder — a diagnostic was already emitted upstream, so
    // skip the redundant message. Anything else that isn't an
    // integer or float surfaces a typed E0001.
    if !matches!(ty, HirType::Error) && !ty.is_numeric() {
        let found = ctx.pretty_type(&ty);
        ctx.err(crate::error::SemanticError::inc_dec_non_numeric(
            &found, span,
        ));
    }
    // No null-producing value (`None`); the type-narrowing drop is a no-op
    // for the numeric target but keeps the reassignment policy uniform.
    invalidate_narrowing(ctx, &lv, None);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::IncDec(HirIncDecExpr { target: lv, op }),
    )
}

/// Walk a [`HirLValue`] to its type, so `assign` / `compound` /
/// `inc_dec` type the result expression from the target rather than a
/// hardcoded `I32`.
///
/// `Index` peels the pointer/array wrappers (`HeapOwned` / `HeapShared`
/// / `Borrow` / `Array` / `ArenaRef`) to reach the element type.
/// Unknown `Local` / `Param` IDs fall back to `Unit` — an upstream error
/// path dropped the binding and already emitted a diagnostic.
pub(crate) fn lvalue_type(ctx: &LowerCtx, lv: &HirLValue) -> HirType {
    match lv {
        HirLValue::Local(id) => ctx.fn_ctx.scope.type_of_local(*id).unwrap_or(HirType::Unit),
        HirLValue::Param(id) => ctx.fn_ctx.scope.type_of_param(*id).unwrap_or(HirType::Unit),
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
            // lookup cannot miss — pin that in debug. The `Unit` fallback
            // survives in release only as a post-error inert value.
            debug_assert!(
                looked.is_some(),
                "lvalue_type: Field layout lookup missed a field access already \
                 validated by access::lookup_field"
            );
            looked.unwrap_or(HirType::Unit)
        }
        // Index / Deref both peel the receiver, and the two peelers agree
        // on a typed `ptr<T>` — `p[i] = v` resolves its slot exactly as
        // `*p = v` does. That agreement is load-bearing rather than tidy:
        // when only `peel_pointer` handled `Ptr`, an index write resolved
        // its slot to `Unit` and the assignment was rejected as "cannot
        // assign T to a slot of type void", while the matching *read*
        // typed as `Unit` and was absorbed silently all the way into
        // codegen.
        //
        // What survives the `unwrap_or` is a genuine post-error residue:
        // an unpeelable receiver (an opaque `ptr`, a non-indexable type)
        // has already been diagnosed upstream by `require_integer_index`
        // / `deref_non_pointer`, so the inert `Unit` adds no second
        // diagnostic.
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
    use super::*;
    use crate::hir_builder::scope::{Symbol, SymbolKind};
    use axle_ast::{Expression, ExpressionKind, NodeId};
    use axle_hir::{ArithOp, BitOp, HirType, LocalId};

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

    fn declare(ctx: &mut LowerCtx, name: &str, id: u32, ty: HirType) {
        ctx.fn_ctx.scope.declare(
            name.into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(id)),
                ty,
                mutability: axle_ast::Mutability::Mutable,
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
        assert!(matches!(a.target, HirLValue::Local(id) if id.0 == 1));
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
        // `x |= 1` must lower to a single `Compound { op: Bit(Or) }`
        // node — not to `Assign(target = BitBinary(read(target),
        // rhs))` which would re-walk the target and (for shapes like
        // `arr[f()] |= 1`) invoke side-effecting subexpressions
        // twice. Codegen's `compound` path resolves the lvalue
        // pointer once and emits load+op+store.
        let mut ctx = LowerCtx::new();
        declare(&mut ctx, "x", 1, HirType::I32);
        let e = compound(&mut ctx, &ident("x"), &AstBinaryOp::BitOr, &int(1), sp());
        let HirExprKind::Compound(c) = e.kind else {
            panic!("expected Compound, got {:?}", e.kind);
        };
        assert_eq!(c.op, CompoundOp::Bit(BitOp::Or));
        assert!(matches!(c.target, HirLValue::Local(id) if id.0 == 1));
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
            codes.contains(&crate::error::ErrorCode::E0001),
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
            !codes.contains(&crate::error::ErrorCode::E0001),
            "a legal integer compound bit must not emit E0001, got {:?}",
            codes
        );
    }

    #[test]
    fn assign_to_undefined_variable_emits_single_diagnostic() {
        // Assigning to an undefined target yields `HirLValue::Error`,
        // whose lvalue-type maps to `Unit`. Without the short-circuit
        // the `Unit` would also fail the assignability gate and stack
        // a spurious `assignment_type_mismatch` on top of the real
        // `undefined_variable`. Exactly one diagnostic must surface.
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
            codes.contains(&crate::error::ErrorCode::E0001),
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
                size: axle_hir::ArraySize::Static(4),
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
            codes.contains(&crate::error::ErrorCode::E0001),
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
