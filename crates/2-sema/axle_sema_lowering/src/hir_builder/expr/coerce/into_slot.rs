//! Lowering a value **into a declared slot** — the shape a target type asks
//! for, before any assignability rule is consulted.
//!
//! Pipeline role: called wherever a value meets a type the author wrote down —
//! a `let` with an annotation, a store, a struct literal's field. Entry: the
//! AST value, the slot's resolved type, and whether that slot owns storage
//! ([`SlotKind`]). Exit: the HIR value, built in the shape the slot needs.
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

use axle_hir_core::ty::{ArraySize, HirType};

use axle_ast::expression::Expression as AstExpression;
use axle_ast::expression::ExpressionKind as AstExprKind;
use axle_hir::build::NodeBuilder;
use axle_hir::expr::HirExpr;

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::coerce::{struct_value, window_store};
use crate::hir_builder::expr::collections::{ArrayRepeatSlot, LiteralStorage};
use crate::hir_builder::expr::mem::value_gestures;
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

/// Whether the declared slot already owns storage, or merely states what the
/// value must be.
///
/// A binding's annotation fixes the value's type and leaves storage to the
/// compiler — `let a : u8[128] = u8[128](0)` is a perfectly good request for a
/// heap buffer. A field's declaration is also its layout: the storage is in the
/// enclosing object, so a `u8[128]` field can hold nothing but its 128 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotKind {
    /// A local binding's declared type.
    Binding,
    /// Storage the enclosing object or aggregate already holds.
    Place,
}

/// Lower `e` in the shape a slot of type `declared_ty` asks for.
///
/// `None` — no annotation, so the value's own type is the answer — routes
/// straight to [`convert_expression`].
pub(crate) fn lower_into_slot(
    ctx: &mut LowerCtx,
    e: &AstExpression,
    declared_ty: Option<&HirType>,
    kind: SlotKind,
) -> HirExpr {
    let lowered = lower_in_slot_shape(ctx, e, declared_ty, kind);
    // The slot is a second place for the value: a struct read whole into it
    // has to say whether it is copied or handed over.
    value_gestures::note_whole_read(ctx, &lowered);
    lowered
}

/// Lower `e` into the slot a `return` fills.
///
/// A returned local or parameter leaves with the frame, so the value has one
/// name before and one after: it is a move, and no gesture is owed. Anything
/// else read whole — a field, an element — stays where it was and is named a
/// second time by the caller.
pub(crate) fn lower_into_return_slot(
    ctx: &mut LowerCtx,
    e: &AstExpression,
    declared_ty: Option<&HirType>,
) -> HirExpr {
    let lowered = lower_in_slot_shape(ctx, e, declared_ty, SlotKind::Place);
    if !lowered.reads_whole_binding() {
        value_gestures::note_whole_read(ctx, &lowered);
    }
    lowered
}

/// The value of `e` in the shape `declared_ty` asks for, with no question
/// asked about what the slot does to the place it was read from.
fn lower_in_slot_shape(
    ctx: &mut LowerCtx,
    e: &AstExpression,
    declared_ty: Option<&HirType>,
    kind: SlotKind,
) -> HirExpr {
    let Some(slot) = declared_ty else {
        return convert_expression(ctx, e);
    };
    // A bounded slot is shaped like its base integer; the window is what
    // `window_store` holds the stored value to, last.
    let declared = slot.peel_bounds();
    // The shape a value adopts is its payload's: a literal written into an
    // `i64 | null` slot is an `i64`, which the wrap below then lifts. Typed
    // against the whole nullable it would keep its default width and be
    // refused by a slot that accepts it.
    let mut lowered = lower_by_shape(ctx, e, Some(declared.peel_nullable()), kind);
    if kind == SlotKind::Place && inline_array_meets_buffer_slot(&lowered.ty, declared) {
        let found = ctx.pretty_type(&lowered.ty);
        let expected = ctx.pretty_type(declared);
        ctx.err(SemanticError::fixed_array_into_buffer_slot(
            &expected, &found, e.span,
        ));
        return ctx.make_error(e.span, declared.clone());
    }
    struct_value::read_through_address(ctx, &mut lowered, declared);
    widen_for_numeric_slot(ctx, &mut lowered, declared);
    wrap_for_nullable_slot(ctx, &mut lowered, declared);
    window_store::check_into_window(ctx, lowered, slot)
}

/// `true` when a `T[N]` value is read into a place that holds a `T[]`.
///
/// The place stores the address of a headered buffer and the value is the
/// elements themselves, so the store has nothing to write.
///
/// A literal never reaches here in that shape — the slot already gave it a
/// buffer — and a binding is not asked: its annotation adopts the layout of
/// what it is given.
fn inline_array_meets_buffer_slot(value: &HirType, declared: &HirType) -> bool {
    let value_is_inline = matches!(
        value,
        HirType::Array {
            size: ArraySize::Static(_),
            ..
        }
    );
    let slot = match declared.peel_nullable() {
        HirType::HeapOwned(inner) => inner.as_ref(),
        other => other,
    };
    value_is_inline && slot.is_dynamic_array()
}

/// Bring a numeric value to the width of the numeric slot that accepts it, as
/// a `Cast` in the tree.
///
/// Assignability lets an `i32` into an `i64` slot. Left as it is, the value
/// keeps its own width in the HIR and the conversion happens only when the
/// store is emitted: no pass between the two can see it, fold through it or
/// reason about the width the slot really holds.
///
/// Like the nullable wrap below, the cast materialises an assignability
/// already established and never creates one: it retypes the value to the
/// slot, so a pair the slot refuses must reach the caller's check unwrapped.
/// `VariableInit` is the context every storing caller checks under; a `return`
/// accepts more, and what it accepts beyond this is settled after its own
/// check (`hir_passes::numeric::return_widening`).
pub(super) fn widen_for_numeric_slot(ctx: &mut LowerCtx, value: &mut HirExpr, declared: &HirType) {
    if value.ty == *declared || !(value.ty.is_numeric() && declared.is_numeric()) {
        return;
    }
    if ctx.is_assignable_in(&value.ty, declared, AssignContext::VariableInit) {
        value.widen_into(ctx.node_ids(), declared);
    }
}

/// Envelope a value already lowered for a slot of type `declared` with the
/// nullable wrapper codegen's store reads.
///
/// Over a pointer payload the two representations coincide; over a **value**
/// payload the tagged `{ i1 present, T }` pair makes a bare `T` land on the
/// present flag — the flag reads the value's low bit and the value reads 0.
///
/// Every path that builds a value and then stores it goes through here — a
/// right-hand side lowered against its slot, and a `??=` whose coalesce rule
/// has already stripped the value back to `T` — so one stamping keeps them in
/// step.
///
/// The wrap materialises an assignability already established on the
/// **payload**; it never creates one. It retypes the value to the whole
/// nullable type, so wrapping a payload that does not reach the slot's inner
/// type would hand the caller's check `Nullable(X)` on both sides, and the
/// `from == to` fast path would answer for the payload no one looked at — a
/// `42` in an `Exception | null` slot, an `Io` in a `Bar | null` field. Asking
/// the whole slot, through the one rule (`nullable_absorbs`), leaves such a
/// value unwrapped and the caller's check then reports it. `VariableInit` is
/// the context every caller of this function checks under.
///
/// A bare `null` is wrapped too where the slot holds the pair: the literal is a null
/// address, and only the pair says which slot it empties. A slot that holds an address
/// takes it as it is.
pub(crate) fn wrap_for_nullable_slot(ctx: &mut LowerCtx, value: &mut HirExpr, declared: &HirType) {
    if !matches!(declared, HirType::Nullable(_)) {
        return;
    }
    let empties_a_pair = value.is_null_literal() && ctx.program.is_tagged_nullable(declared);
    if matches!(value.ty, HirType::Nullable(_)) && !empties_a_pair {
        return;
    }
    if ctx.is_assignable_in(&value.ty, declared, AssignContext::VariableInit) {
        value.lift_into_nullable(ctx.node_ids(), declared);
    }
}

/// The declared type threaded into the initialiser as target context, by the
/// shape that can use it: an `IntLiteral` adopts the declared int width, an
/// `ArrayRepeat` re-types its fill literal, a lambda adopts the signature.
fn lower_by_shape(
    ctx: &mut LowerCtx,
    e: &AstExpression,
    declared_ty: Option<&HirType>,
    kind: SlotKind,
) -> HirExpr {
    match &e.kind {
        AstExprKind::IntLiteral(_)
        | AstExprKind::FloatLiteral(_)
        | AstExprKind::Unary { .. }
        | AstExprKind::Binary { .. } => lower_scalar_constant(ctx, e, declared_ty),

        // Both array literals must answer the same: a value written into a
        // **dynamic** `T[]` slot has to carry the `[capacity|length]` header
        // that slot's free and bounds check read, so neither may stay the
        // headerless inline one — `i32[4](7)` into a struct field was the half
        // that did not, and a `[4 x i32]` into a `ptr` an internal codegen error.
        AstExprKind::ArrayRepeat { value, count } => {
            let target_elem = declared_ty.and_then(declared_array_elem);
            expr::collections::array_repeat_with_target(
                ctx,
                value,
                count,
                target_elem,
                repeat_slot(declared_ty, kind),
                e.span,
            )
        }

        // `let items : Trait[] = [a, b, c];` — thread the declared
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
            let storage = if slot_is_dynamic_array(declared_ty) {
                LiteralStorage::Dynamic
            } else {
                LiteralStorage::Inline
            };
            expr::collections::array_init_with_target(ctx, elems, target_elem, storage, e.span)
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
        // `let g : f32 = c ? 0.0 : 1.0;` — a choice between constants is typed by
        // the slot as one constant is.
        AstExprKind::Ternary { .. } => lower_adopting_width(ctx, e, declared_ty),
        _ => expr::convert_expression(ctx, e),
    }
}

/// A literal, a signed literal or a constant integer expression, typed by the
/// slot it flows into.
///
/// Shared by every boundary that has a declared type, including the fill of a
/// `T[N](v)` constructor: the fill must be typed by the element the slot holds,
/// or `-5` stays an `i32` in an `i64[N]` and the constructor allocates a buffer
/// of the wrong stride.
pub(crate) fn lower_scalar_constant(
    ctx: &mut LowerCtx,
    e: &AstExpression,
    declared_ty: Option<&HirType>,
) -> HirExpr {
    match &e.kind {
        AstExprKind::IntLiteral(v) => {
            expr::literals::int_literal_with_target(ctx, *v, declared_ty, e.span)
        }
        AstExprKind::FloatLiteral(v) => {
            expr::literals::float_literal_with_target(ctx, *v, declared_ty, e.span)
        }
        // `let x : i8 = -85;` — the sign is a prefix operator in the AST, so
        // without this the declared type reaches `85` and not `-85` and the
        // literal takes its own width. `unary::negated_literal` folds the
        // negation in, reconciling the two forms.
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
        _ => convert_expression(ctx, e),
    }
}

/// A constant integer or float expression typed by the slot, or the value's
/// own lowering when it is not one.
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
    lower_adopting_width(ctx, e, declared_ty)
}

/// Lower `e`, then let the slot give its width to a constant that has none: a
/// float constant expression (`1.0 / 3.0` is `f32` arithmetic in an `f32` slot)
/// and a literal shifted by a variable.
fn lower_adopting_width(
    ctx: &mut LowerCtx,
    e: &AstExpression,
    declared_ty: Option<&HirType>,
) -> HirExpr {
    let mut value = expr::convert_expression(ctx, e);
    if let Some(declared) = declared_ty {
        value.adopt_float_width(declared);
        value.adopt_shifted_width(declared);
    }
    value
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

/// What the slot asks of a `T[N](v)` initialiser: a header-bearing buffer for a
/// dynamic `T[]`, the place's own N elements where the storage already exists,
/// or nothing where the declaration leaves the value's shape free.
///
/// The two array spellings are the two shapes a buffer can take, and a literal
/// that guessed would be wrong for one of them: headerless is a dangling
/// buffer under a dynamic slot's free, and a pointer is no value at all for an
/// inline place. A binding is asked for neither — see [`SlotKind`].
fn repeat_slot(declared_ty: Option<&HirType>, kind: SlotKind) -> ArrayRepeatSlot {
    match declared_ty {
        Some(HirType::Array {
            size: ArraySize::Static(count),
            ..
        }) if matches!(kind, SlotKind::Place) => ArrayRepeatSlot::Inline { count: *count },
        _ if slot_is_dynamic_array(declared_ty) => ArrayRepeatSlot::Header,
        _ => ArrayRepeatSlot::Free,
    }
}
