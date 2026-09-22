//! Lowering a value **into a declared slot** — the shape a target type asks
//! for, before any assignability rule is consulted.
//!
//! Pipeline role: called wherever a value meets a type the author wrote down —
//! a `let` with an annotation, a store, a struct literal's field. Entry: the
//! AST value and the slot's resolved type. Exit: the HIR value, built in the
//! shape the slot needs.
//!
//! # Why this is not "convert, then check"
//!
//! Several shapes have no type of their own until a target gives them one.
//! `600851475143` is an `i32` that wraps unless the slot says `i64`; `-85` is
//! a prefix operator over a literal, so the width has to reach through the
//! negation to the number under it; `[a, b, c]` is a headerless inline array
//! unless the slot says `T[]`, in which case it must carry the
//! `[capacity|length]` header that slot's `free` and bounds check assume; an
//! untyped lambda parameter has nothing to infer from but the slot's
//! signature. Converting first and checking after rejects all four, or worse,
//! accepts them in a shape the slot cannot hold.
//!
//! # One producer, or the same value means two things
//!
//! Every boundary that has a declared type calls this one function. A
//! boundary that lowered its value its own way would make the value's meaning
//! depend on where it was written — `-85` into an `i8` is `-85` in a `let` and
//! something else in a struct literal — and that difference is invisible at
//! both sites, because each one reads as if it were the only one.

use axle_ast::expression::ExpressionKind as AstExprKind;
use axle_ast::Expression as AstExpression;
use axle_hir::build::NodeBuilder;
use axle_hir::{ArraySize, HirExpr, HirType};

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::wrap_nullable_param;
use crate::hir_builder::expr::{self, convert_expression};

/// The element type a declared array-ish slot holds, or `None` when the slot
/// is not one. The owning layer is stepped through rather than counted as the
/// array: a `T[]` field is written `HeapOwned(Array { T })`, and the element
/// an array literal's members must become is `T`, not the array.
pub(crate) fn declared_array_elem(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::Array { elem, .. } => Some(elem),
        HirType::HeapOwned(inner) => declared_array_elem(inner),
        _ => None,
    }
}

/// Lower `e` in the shape a slot of type `declared_ty` asks for.
///
/// `None` — no annotation, so the value's own type is the answer — routes
/// straight to [`convert_expression`].
pub(crate) fn lower_into_slot(
    ctx: &mut LowerCtx,
    e: &AstExpression,
    declared_ty: Option<&HirType>,
) -> HirExpr {
    let Some(declared) = declared_ty else {
        return convert_expression(ctx, e);
    };
    let declared_ty = Some(declared);
    let mut lowered = lower_by_shape(ctx, e, declared_ty);
    // A value widening into a `T | null` slot carries the wrap that gives it
    // the nullable representation, stamped here rather than left to whichever
    // lowerer happens to emit the store.
    //
    // Over a pointer payload the two representations coincide and nothing
    // downstream could tell; over a **value** payload `T | null` is the tagged
    // `{ i1 present, T }` pair, and a bare `T` written into that slot lands on
    // the present flag — the flag then reads as the low bit of the value and
    // the value reads as 0. Three paths share this function — an annotated
    // `let`, a struct literal's field, an assignment's right-hand side — and
    // stamping it once here is what keeps them from answering differently.
    if matches!(declared, HirType::Nullable(_)) && !matches!(lowered.ty, HirType::Nullable(_)) {
        wrap_nullable_param(ctx.node_ids(), &mut lowered, declared);
    }
    lowered
}

/// The declared type threaded into the initialiser as target context, by the
/// shape that can use it: an `IntLiteral` adopts the declared int width, an
/// `ArrayRepeat` re-types its fill literal, a lambda adopts the signature.
fn lower_by_shape(ctx: &mut LowerCtx, e: &AstExpression, declared_ty: Option<&HirType>) -> HirExpr {
    match &e.kind {
        AstExprKind::IntLiteral(v) => {
            expr::literals::int_literal_with_target(ctx, *v, declared_ty, e.span)
        }
        AstExprKind::FloatLiteral(v) => {
            expr::literals::float_literal_with_target(ctx, *v, declared_ty, e.span)
        }
        // `let x : i8 = -85;` — the sign is a prefix operator in the AST,
        // so without this the declared type reaches `85` and not `-85`,
        // and the literal takes its own default width. The negation is
        // folded into the literal by `unary::negated_literal`, which is
        // where the two forms are reconciled.
        AstExprKind::Unary { op, operand } => {
            match expr::coerce::unary::negated_literal(op, operand) {
                Some(v) => expr::literals::int_literal_with_target(ctx, v, declared_ty, e.span),
                None => match expr::coerce::unary::negated_float_literal(op, operand) {
                    Some(v) => {
                        expr::literals::float_literal_with_target(ctx, v, declared_ty, e.span)
                    }
                    None => const_int_or_value(ctx, e, declared_ty),
                },
            }
        }
        // `let a : i8 = 1 + 1;` / `let c : u32 = ~0;` — the slot types a
        // constant integer expression exactly as it types a single literal,
        // by reaching every literal in it (`const_int`). An expression with a
        // typed value in it is not one, and keeps the promotion rule.
        AstExprKind::Binary { .. } => const_int_or_value(ctx, e, declared_ty),
        // The two array literals answer the same question and must answer it
        // the same way: a value written into a **dynamic** `T[]` slot has to
        // carry the `[capacity|length]` header that slot's free and bounds
        // check read, so neither form may stay the headerless inline one.
        // `i32[4](7)` into a struct field was the half that did not, and the
        // store of a `[4 x i32]` into a `ptr` was an internal codegen error.
        AstExprKind::ArrayRepeat { value, count } => {
            let target_elem = declared_ty.and_then(declared_array_elem);
            let headered = slot_is_dynamic_array(declared_ty);
            expr::collections::array_repeat_with_target(
                ctx,
                value,
                count,
                target_elem,
                headered,
                e.span,
            )
        }
        // `let items : dyn Trait[] = [a, b, c];` — thread the declared
        // element type so each element coerces into the trait slot (a
        // class flows in directly, a struct / enum / primitive is boxed).
        // Without the hint the literal would infer a concrete first-element
        // type and reject the heterogeneous mix.
        AstExprKind::ArrayInit(elems) => {
            let target_elem = declared_ty.and_then(declared_array_elem);
            // A `let x : T[] = [a, b, c]` (declared type dynamic) makes the
            // literal a heap `T[]` (`HeapArrayInit`) for a scalar / trait
            // element, so it can flow into a `T[]` parameter and be freed
            // once off its header — instead of a headerless inline array.
            let dynamic = slot_is_dynamic_array(declared_ty);
            expr::collections::array_init_with_target(ctx, elems, target_elem, dynamic, e.span)
        }
        // `let f : (T) => R = (x) => …` — thread the declared function type
        // so an untyped lambda parameter infers and a block-body lambda
        // adopts the declared return type.
        AstExprKind::Lambda { .. } => {
            if let Some(HirType::Function(sig)) = declared_ty {
                ctx.fn_ctx.expected_lambda_sig = Some(sig.clone());
            }
            expr::convert_expression(ctx, e)
        }
        _ => expr::convert_expression(ctx, e),
    }
}

/// A constant integer expression typed by the slot, or the value's own
/// lowering when it is not one.
fn const_int_or_value(
    ctx: &mut LowerCtx,
    e: &AstExpression,
    declared_ty: Option<&HirType>,
) -> HirExpr {
    if let Some(declared) = declared_ty {
        if let Some(typed) = expr::coerce::const_int::lower(ctx, e, declared) {
            return typed;
        }
    }
    expr::convert_expression(ctx, e)
}

/// Whether the slot is a **dynamic** `T[]` — the one whose free and bounds
/// check read a `[capacity|length]` header, so a literal written into it must
/// carry one.
///
/// Asked once for both array literals: the two shapes reach the same slot and
/// a rule that held for one of them is how `i32[4](7)` came to be stored
/// headerless where `[1, 2, 3]` was not.
fn slot_is_dynamic_array(declared_ty: Option<&HirType>) -> bool {
    matches!(
        declared_ty,
        Some(HirType::Array {
            size: ArraySize::Dynamic,
            ..
        })
    )
}
