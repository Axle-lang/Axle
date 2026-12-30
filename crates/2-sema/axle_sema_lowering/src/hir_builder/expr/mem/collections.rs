//! Collection / compound literals and indexed access: `[a, b, c]`,
//! `(a, b)`, `T[N](v)`, `a[i]`.
//!
//! [`array_init`] / [`tuple_init`] propagate their children's types: an
//! `ArrayInit` takes its first element's type (or `Unit` if empty, a
//! best-effort the join of all elements could sharpen), a `TupleInit` builds a
//! [`HirType::Tuple`] from each child's type. [`array_repeat`] routes upstream
//! between stack promotion (literal, small, side-effect-free fill →
//! `ArrayInit`) and the heap fallback (`ArrayRepeat`). [`index_access`]
//! resolves SIMD lane extraction, requires an integer index (shared with the
//! write path), and stamps the `BoundsCheckPolicy` codegen reads.

use axle_diagnostics::Span;
use axle_hir_core::ty::{ArraySize, HirType, TupleShape};
use axle_hir_core::vector::VectorShape;
use axle_hir_core::verdict::{AccessBytes, HirAllocStrategy, IndexSignedness};

use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_hir::expr::{HirArraySegment, HirExpr, HirExprKind, HirIndexExpr};
use axle_hir::program::HirTypeDef;

use axle_sema_facts::cfg::unwind;

pub(crate) use super::array_repeat::{array_repeat, array_repeat_with_target, ArrayRepeatSlot};
use super::{array_buf_binding, array_concat, shared_array, value_gestures};
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::bounds::check_index_access;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::access_grp::access;
use crate::hir_builder::expr::dispatch::calls::{try_box_coercion, vector_builtins};
use crate::hir_builder::expr::{coerce, convert_expression};

pub(crate) fn array_init(ctx: &mut LowerCtx, elements: &[AstExpression], span: Span) -> HirExpr {
    array_init_with_target(ctx, elements, None, LiteralStorage::Inline, span)
}

/// Where the slot a `[a, b, c]` literal flows into keeps its elements.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiteralStorage {
    /// A fixed `T[N]` or an undeclared slot: the elements live inline.
    Inline,
    /// A dynamic `T[]` slot, whose teardown frees a headered heap buffer.
    Dynamic,
}

/// Lower an `[a, b, c]` array literal, optionally coercing each element
/// into a declared element type.
///
/// When the declared element type is a **trait object** (`Trait[]`),
/// each element is coerced into the trait slot exactly as a call argument
/// would be: a class declarer flows in as its object pointer,
/// a struct / enum / primitive is boxed via [`try_box_coercion`]. The
/// array's element type is then the trait itself, so a later `arr[i].m()`
/// dispatches dynamically off the loaded object's `__type_id`. A
/// non-declarer element is rejected with the element-type diagnostic.
///
/// With any other declared element type the literal stays homogeneous and
/// the declared type is the element type: every element is lowered into it,
/// so an untyped literal takes the slot's width rather than its own, and
/// every element must be assignable to it (numeric widening allowed).
/// Without a declared type the first element's type is the answer.
pub(crate) fn array_init_with_target(
    ctx: &mut LowerCtx,
    elements: &[AstExpression],
    target_elem: Option<&HirType>,
    storage: LiteralStorage,
    span: Span,
) -> HirExpr {
    // A literal containing ≥1 `...spread` element is not a fixed-arity
    // array: its length is only known at run time, so it lowers to an
    // `ArrayConcat` (always dynamic, heap) rather than `ArrayInit` /
    // `HeapArrayInit`. Each element becomes a segment (spread or plain).
    if elements
        .iter()
        .any(|e| matches!(e.kind, ExpressionKind::Spread(_)))
    {
        let segments = elements
            .iter()
            .map(|e| match &e.kind {
                ExpressionKind::Spread(inner) => {
                    HirArraySegment::Spread(convert_expression(ctx, inner))
                }
                _ => HirArraySegment::One(convert_expression(ctx, e)),
            })
            .collect();
        return array_concat::build_array_concat(ctx, segments, span);
    }

    // `Trait[]`: coerce every element into the trait slot and take
    // the array's element type from the trait, not from the first
    // element (a class / struct / enum mix has no common concrete type —
    // the trait is the shared one).
    if let Some(trait_ty) = target_elem.filter(|t| is_trait_object(ctx, t)) {
        let mut hir_elems: Vec<HirExpr> = elements
            .iter()
            .map(|e| convert_expression(ctx, e))
            .collect();
        coerce_trait_elements(ctx, &mut hir_elems, trait_ty);
        return finish_array(ctx, hir_elems, trait_ty.clone(), storage, span);
    }

    // Each element is lowered *into* the declared element type, through the
    // one door a scalar slot takes: a bare `0` in an `i64[]` is an `i64`,
    // where its own width would be `i32` and the per-slot store would write
    // four bytes into a slot holding eight.
    let hir_elems: Vec<HirExpr> = elements
        .iter()
        .map(|e| {
            coerce::into_slot::lower_into_slot(
                ctx,
                e,
                target_elem,
                coerce::into_slot::SlotKind::Place,
            )
        })
        .collect();

    let elem_ty = target_elem
        .cloned()
        .or_else(|| hir_elems.first().map(|e| e.ty.clone()))
        .unwrap_or(HirType::Unit);

    // Array-literal element-type homogeneity: every element must share the
    // element type. Numeric widening is allowed, so int literals can sit
    // alongside typed int slots. A declared type answers for the first
    // element too; an inferred one *is* the first element.
    for e in hir_elems.iter().skip(usize::from(target_elem.is_none())) {
        if !ctx.is_assignable_in(&e.ty, &elem_ty, AssignContext::MatchArm) {
            let expected = ctx.pretty_type(&elem_ty);
            let found = ctx.pretty_type(&e.ty);
            ctx.err(SemanticError::array_heterogeneous(
                &expected, &found, e.span,
            ));
        }
    }
    finish_array(ctx, hir_elems, elem_ty, storage, span)
}

/// Build the array-literal HIR node. The headerless inline `ArrayInit` typed
/// `Array { Static(N) }` is the default, and the only shape a **non-dynamic**
/// slot (a fixed `T[N]`) can take: under a dynamic slot's teardown it would
/// double-free or read a bogus length.
///
/// A literal that **targets a dynamic `T[]` slot** must carry the
/// `[capacity|length]` header that slot's teardown / bounds-check assume, and
/// takes one of two shapes:
///
/// - the anonymous heap `HeapArrayInit` typed `Array { Dynamic }`, freed off
///   its header at scope exit. Admissible only when the element needs no
///   per-slot cleanup (a scalar or a trait object) **and** no element can leave
///   the frame before it yields its value — this node allocates before it
///   evaluates any element and is bound to a local only once all of them have
///   produced their values, so an exit taken from inside one leaves the buffer
///   anonymous and unreleasable;
/// - the named buffer of
///   [`super::array_buf_binding::desugar_into_dynamic_slot`], which binds it
///   first. The only shape an owning element can take, and it serves a raising
///   element for free.
///
/// Both conditions are read off the element, never off the literal's size, so
/// the all-constant case keeps `HeapArrayInit` and the block copy it folds to.
fn finish_array(
    ctx: &mut LowerCtx,
    hir_elems: Vec<HirExpr>,
    elem_ty: HirType,
    storage: LiteralStorage,
    span: Span,
) -> HirExpr {
    let dynamic = storage == LiteralStorage::Dynamic;
    let anonymous_ok =
        is_heapable_elem(ctx, &elem_ty) && !hir_elems.iter().any(unwind::subtree_unwinds);
    if dynamic && anonymous_ok {
        let ty = HirType::Array {
            elem: Box::new(elem_ty),
            size: ArraySize::Dynamic,
        };
        return ctx.make_expr(
            span,
            ty,
            HirExprKind::HeapArrayInit {
                elements: hir_elems,
                strategy: HirAllocStrategy::LibcUnzeroed,
            },
        );
    }
    // An empty `[]` with no declared element (`Unit`) or an already-errored
    // element keeps the inert `Static` form — nothing to own, nothing to raise.
    if dynamic && !hir_elems.is_empty() && !matches!(elem_ty, HirType::Unit | HirType::Error) {
        return array_buf_binding::desugar_into_dynamic_slot(ctx, hir_elems, elem_ty, span);
    }
    let ty = HirType::Array {
        elem: Box::new(elem_ty),
        size: ArraySize::Static(hir_elems.len() as u64),
    };
    ctx.make_expr(span, ty, HirExprKind::ArrayInit(hir_elems))
}

/// A dynamic `T[]` literal is materialised on the heap only for element types
/// with no per-slot cleanup: a scalar (copied) or a trait object (whose box is
/// conservatively leaked, independent of the array buffer). Those free the
/// buffer once with no double-free of the elements. Every other element type
/// keeps the inline `Static` form (see [`finish_array`]).
fn is_heapable_elem(ctx: &LowerCtx, elem: &HirType) -> bool {
    is_scalar_elem(elem) || is_trait_object(ctx, elem)
}

/// `true` when `elem` is an element a collection stores **by value**:
/// a value primitive, or a `Future<T>` handle, which is an `i64` in the
/// handle space and copies the same way.
///
/// Deliberately wider than [`HirType::is_value_primitive`] by exactly
/// those two — an element that owns something needs the refcount and
/// teardown bookkeeping this answer says is unnecessary.
pub(super) fn is_scalar_elem(elem: &HirType) -> bool {
    elem.is_value_primitive() || elem.is_future_handle()
}

/// `true` when `ty` is a trait reference — the element type of a `Trait[]`,
/// bare ([`HirType::User`] over a [`HirTypeDef::Trait`]) or applied
/// ([`HirType::TraitObject`]). Every other shape (a class, a value type, a
/// primitive) resolves the array through the homogeneous path.
pub(super) fn is_trait_object(ctx: &LowerCtx, ty: &HirType) -> bool {
    match ty {
        HirType::User(id) => matches!(ctx.program.type_def(*id), HirTypeDef::Trait { .. }),
        HirType::TraitObject { .. } => true,
        _ => false,
    }
}

/// Coerce each element of a `Trait[]` literal into the trait slot:
/// box a value type / primitive, pass a class declarer
/// through untouched, and reject a non-declarer with the element-type
/// diagnostic (the same E0001 a heterogeneous literal raises, the expected
/// type being the trait).
fn coerce_trait_elements(ctx: &mut LowerCtx, elems: &mut [HirExpr], trait_ty: &HirType) {
    for e in elems.iter_mut() {
        // A struct / enum / primitive is boxed into a tagged class-box so
        // it carries the `__type_id` header trait dispatch reads; a class
        // declarer is left as its own object pointer.
        if try_box_coercion(ctx, e, trait_ty) {
            continue;
        }
        if !ctx.is_assignable_in(&e.ty, trait_ty, AssignContext::CallArgument) {
            let expected = ctx.pretty_type(trait_ty);
            let found = ctx.pretty_type(&e.ty);
            ctx.err(SemanticError::array_heterogeneous(
                &expected, &found, e.span,
            ));
        }
    }
}

pub(crate) fn tuple_init(ctx: &mut LowerCtx, elements: &[AstExpression], span: Span) -> HirExpr {
    let hir_elems: Vec<HirExpr> = elements
        .iter()
        .map(|e| convert_expression(ctx, e))
        .collect();
    // A member is a second place for the value it reads, as a struct
    // literal's field is.
    for member in &hir_elems {
        value_gestures::note_whole_read(ctx, member);
    }
    // A tuple *literal* names nothing: `(a, b)` has positions, and the
    // labels a value may be read under come from the type it flows into.
    let ty = HirType::Tuple(TupleShape::unlabelled(
        hir_elems.iter().map(|e| e.ty.clone()).collect(),
    ));
    ctx.make_expr(span, ty, HirExprKind::TupleInit(hir_elems))
}

pub(crate) fn index_access(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    index: &AstExpression,
    span: Span,
) -> HirExpr {
    let receiver = convert_expression(ctx, object);
    let receiver = shared_array::array_view(ctx, receiver);
    if !access::require_non_null_indexable(ctx, &receiver, span) {
        return ctx.make_error(span, HirType::Error);
    }

    // Reading through a raw `ptr<T>` index is unchecked pointer arithmetic —
    // the same operation `index_access_lvalue` gates on the write side, legal
    // only inside `unsafe`. Both directions must gate: `unsafe` is erased
    // before codegen (an `unsafe` block lowers to a plain `HirStmtKind::Block`),
    // so this is the only place the confinement can be enforced at all.
    if matches!(receiver.ty, HirType::Ptr(_)) && !ctx.in_unsafe() {
        ctx.err(SemanticError::raw_ptr_op_outside_unsafe(
            "indexing a `ptr<T>`",
            span,
        ));
    }

    // SIMD lane extraction: `v[k]` on a `Vec` receiver lowers to an
    // `extractelement` (VectorBuiltin Extract), not an array GEP. The
    // lane index must be a const in `[0, lanes)` — validated in
    // `build_lane_extract` (E0716 family on miss).
    if let Some(shape) = VectorShape::from_vec_type(&receiver.ty) {
        let idx = convert_expression(ctx, index);
        return vector_builtins::build_lane_extract(ctx, shape, receiver, idx, span);
    }

    let idx = convert_expression(ctx, index);

    // The index must be an integer — shared with the write path
    // (`arr[i] = …`) so both stamp the same invariant for codegen.
    access::require_integer_index(ctx, &idx, span);
    index_of_lowered(ctx, receiver, idx, span)
}

/// Build `receiver[idx]` from two **already-lowered** operands.
///
/// The tail of [`index_access`], reachable on its own because the array
/// `for-of` desugar (`stmt::loops::for_of_array`) has to build the same read from
/// synthesised locals rather than from source expressions. Sharing it is
/// what keeps one bounds verdict: the rule lives in
/// `bounds::check_index_access` (also the lvalue path's), and its answer
/// is the guard policy codegen reads — `Elided` when the index is
/// provably in range, `Checked` otherwise.
pub(crate) fn index_of_lowered(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    idx: HirExpr,
    span: Span,
) -> HirExpr {
    let bounds = check_index_access(
        &receiver,
        &idx,
        &ctx.fn_ctx.bounds_scope,
        &mut ctx.errors,
        span,
    );
    let ty = receiver
        .ty
        .peel_indexable()
        .cloned()
        .unwrap_or(HirType::Unit);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            // A placeholder: `hir_analyses::index_signedness` stamps the real
            // verdict after lowering, and codegen reads that (CONV-001).
            idx_signedness: IndexSignedness::default(),
            check: bounds.check,
            len_source: bounds.len_source,
            bytes: AccessBytes::default(),
        }),
    )
}

#[cfg(test)]
#[path = "collections_tests.rs"]
mod tests;
