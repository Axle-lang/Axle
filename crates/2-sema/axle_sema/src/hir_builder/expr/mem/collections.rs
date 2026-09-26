//! Collection / compound literals and indexed access: `[a, b, c]`,
//! `(a, b)`, `T[N](v)`, `a[i]`.
//!
//! `array_init` / `tuple_init` propagate their children's types:
//! an `ArrayInit` takes its first element's type (or `Unit` if empty,
//! a best-effort the join of all elements could sharpen), a
//! `TupleInit` builds a `HirType::Tuple` from each child's type.
//! `array_repeat` routes upstream between stack promotion (literal,
//! small, side-effect-free fill → `ArrayInit`) and the heap fallback
//! (`ArrayRepeat`). `index_access` resolves SIMD lane extraction,
//! requires an integer index (shared with the write path), and stamps
//! the `BoundsCheckPolicy` codegen reads.

use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_diagnostics::Span;
use axle_hir::{
    refresh_subtree_ids, AccessBytes, ArraySize, HirAllocStrategy, HirArraySegment, HirExpr,
    HirExprKind, HirIndexExpr, HirType, HirTypeDef, IndexSignedness, NodeBuilder, TupleShape,
};
use axle_hir_facts::cfg::unwind;

use super::{array_buf_binding, array_concat, shared_array};
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::bounds::check_index_access;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::access_grp::access;
use crate::hir_builder::expr::dispatch::calls::{try_box_coercion, vector_builtins};
use crate::hir_builder::expr::leaves::literals;
use crate::hir_builder::expr::{coerce, convert_expression};

pub(crate) fn array_init(ctx: &mut LowerCtx, elements: &[AstExpression], span: Span) -> HirExpr {
    array_init_with_target(ctx, elements, None, false, span)
}

/// Lower an `[a, b, c]` array literal, optionally coercing each element
/// into a declared element type.
///
/// When the declared element type is a **trait object** (`dyn Trait[]`),
/// each element is coerced into the trait slot exactly as a call argument
/// would be: a class implementer flows in as its object pointer,
/// a struct / enum / primitive is boxed via [`try_box_coercion`]. The
/// array's element type is then the trait itself, so a later `arr[i].m()`
/// dispatches dynamically off the loaded object's `__type_id`. A
/// non-implementer element is rejected with the element-type diagnostic.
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
    dynamic: bool,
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

    // `dyn Trait[]`: coerce every element into the trait slot and take
    // the array's element type from the trait, not from the first
    // element (a class / struct / enum mix has no common concrete type —
    // the trait is the shared one).
    if let Some(trait_ty) = target_elem.filter(|t| is_trait_object(ctx, t)) {
        let mut hir_elems: Vec<HirExpr> = elements
            .iter()
            .map(|e| convert_expression(ctx, e))
            .collect();
        coerce_trait_elements(ctx, &mut hir_elems, trait_ty);
        return finish_array(ctx, hir_elems, trait_ty.clone(), dynamic, span);
    }

    // Each element is lowered *into* the declared element type, through the
    // one door a scalar slot takes: a bare `0` in an `i64[]` is an `i64`,
    // where its own width would be `i32` and the per-slot store would write
    // four bytes into a slot holding eight.
    let hir_elems: Vec<HirExpr> = elements
        .iter()
        .map(|e| coerce::into_slot::lower_into_slot(ctx, e, target_elem))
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
    finish_array(ctx, hir_elems, elem_ty, dynamic, span)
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
    dynamic: bool,
    span: Span,
) -> HirExpr {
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
                strategy: HirAllocStrategy::LibcMalloc,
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
/// a value primitive, or a concurrency handle (`Task` / `Future`), which
/// is an `i64` in the handle space and copies the same way.
///
/// Deliberately wider than [`HirType::is_value_primitive`] by exactly
/// those two — an element that owns something needs the refcount and
/// teardown bookkeeping this answer says is unnecessary.
pub(super) fn is_scalar_elem(elem: &HirType) -> bool {
    elem.is_value_primitive() || elem.is_concurrency_handle()
}

/// `true` when `ty` is a bare trait reference — the element type of a
/// `dyn Trait[]`. A trait-typed slot is `HirType::User(id)` whose
/// definition is [`HirTypeDef::Trait`]; every other shape (a class, a
/// value type, a primitive) resolves the array through the homogeneous
/// path.
pub(super) fn is_trait_object(ctx: &LowerCtx, ty: &HirType) -> bool {
    matches!(ty, HirType::User(id) if matches!(ctx.program.type_def(*id), HirTypeDef::Trait { .. }))
}

/// Coerce each element of a `dyn Trait[]` literal into the trait slot:
/// box a value type / primitive, pass a class implementer
/// through untouched, and reject a non-implementer with the element-type
/// diagnostic (the same E0001 a heterogeneous literal raises, the expected
/// type being the trait).
fn coerce_trait_elements(ctx: &mut LowerCtx, elems: &mut [HirExpr], trait_ty: &HirType) {
    for e in elems.iter_mut() {
        // A struct / enum / primitive is boxed into a tagged class-box so
        // it carries the `__type_id` header trait dispatch reads; a class
        // implementer is left as its own object pointer.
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

/// Lower the typed-array constructor `T[count]` (zero-init) or
/// `T[count](value)` (explicit fill). The parser synthesises a
/// language-default value when the explicit-fill form is omitted, so
/// sema receives a uniform `(value, count)` shape regardless of which
/// surface form the user wrote.
///
/// `count` must be a non-negative integer literal — sema records it on
/// the static-size field of the resulting type so codegen can both
/// size the malloc and emit a fill loop without re-deriving the bound.
///
/// When `count` is a small literal AND the element is a primitive
/// AND `value` is side-effect-free, we emit
/// `HirExprKind::ArrayInit(vec![value; count])` instead.
/// That routes through the existing literal-array path, which
/// codegen lowers as an entry-block `alloca` — no `malloc`, no
/// memset. The heap path stays the default for big / dynamic /
/// non-primitive arrays so `bool[2_000_000]` still survives
/// the 1 MiB Windows stack.
pub(crate) fn array_repeat(
    ctx: &mut LowerCtx,
    value: &AstExpression,
    count: &AstExpression,
    span: Span,
) -> HirExpr {
    array_repeat_with_target(ctx, value, count, None, false, span)
}

/// `array_repeat` with the declared element type threaded in as the
/// fill value's target (e.g. `f32` from a `let a : f32[N] = f32[N]`
/// declaration). The element type of `f32[N]` is named explicitly, but
/// the parser synthesises the default fill as a bare literal (`0.0`,
/// which defaults to `f64`); without the hint the inferred element
/// type would be that literal's default, not the declared one, so a
/// narrower element annotation (`f32`, `i8`, `i16`) tripped a spurious
/// `f64* vs f32` / width mismatch. Threading the target re-types the
/// fill literal to the declared element so the constructor's type
/// matches the slot. Restricted to a literal fill: a non-literal value
/// keeps its own type, so a genuine `f32[N](someF64Expr)` mismatch is
/// still diagnosed downstream.
pub(crate) fn array_repeat_with_target(
    ctx: &mut LowerCtx,
    value: &AstExpression,
    count: &AstExpression,
    target_elem: Option<&HirType>,
    headered: bool,
    span: Span,
) -> HirExpr {
    array_repeat_impl(ctx, value, count, target_elem, headered, span)
}

/// The body behind [`array_repeat_with_target`]. `headered` forces the
/// heap-with-header dynamic-array layout: stack promotion is bypassed and the
/// resulting `ArrayRepeat` node carries `headered = true` for `alloc_routing`
/// + codegen to read.
///
/// That is what a store into a dynamic `T[]` slot needs — a class or struct
/// field, or any place whose free and bounds check assume the
/// `[ capacity | length ]` header. Without it an inline `T[N]` is a headerless
/// (often stack-promoted, so also dangling) buffer freed as if it were
/// headered, at `ptr - 16`: heap corruption.
fn array_repeat_impl(
    ctx: &mut LowerCtx,
    value: &AstExpression,
    count: &AstExpression,
    target_elem: Option<&HirType>,
    headered: bool,
    span: Span,
) -> HirExpr {
    let hir_value = match (&value.kind, target_elem) {
        (ExpressionKind::IntLiteral(v), Some(t)) => {
            literals::int_literal_with_target(ctx, *v, Some(t), value.span)
        }
        (ExpressionKind::FloatLiteral(v), Some(t)) => {
            literals::float_literal_with_target(ctx, *v, Some(t), value.span)
        }
        _ => convert_expression(ctx, value),
    };
    let hir_count = convert_expression(ctx, count);
    let elem_ty = hir_value.ty.clone();

    let int_count = match &count.kind {
        ExpressionKind::IntLiteral(n) if *n >= 0 => Some(*n as u64),
        _ => None,
    };
    if int_count.is_none() {
        ctx.err(SemanticError::array_repeat_non_const(span));
    }

    // A `headered` store into a dynamic `T[]` slot must stay on the
    // heap-with-header path: a stack-promoted buffer carries no header and
    // dangles once its frame pops, so the field's `FreeArray` at `ptr - 16`
    // would corrupt the heap. Skip the promotion entirely for it.
    if !headered {
        if let Some(c) = int_count {
            if let Some(elem_bytes) = elem_ty.storage_size_bytes() {
                // Saturating mul: if the multiplication overflows u64
                // (only possible for absurd `count` values that the
                // `STACK_ARRAY_MAX_COUNT` check rejects anyway), the
                // saturated `u64::MAX` exceeds the threshold and falls
                // through to the heap path. Never UB.
                let total = elem_bytes.saturating_mul(c);
                if c <= STACK_ARRAY_MAX_COUNT
                    && total <= STACK_ARRAY_BYTES_THRESHOLD
                    && is_side_effect_free(&hir_value)
                {
                    // Each fill element is a fresh clone of the value with its
                    // own node-id range. A bare `hir_value.clone()` repeated
                    // `c` times aliases one `HirNodeId` across every element,
                    // and program-wide node-id uniqueness underpins codegen's
                    // per-node caches and the identity-keyed sema analyses —
                    // `refresh_subtree_ids` re-stamps every node of each clone.
                    let elements = (0..c)
                        .map(|_| {
                            let mut e = hir_value.clone();
                            refresh_subtree_ids(&mut e, ctx.node_ids());
                            e
                        })
                        .collect::<Vec<_>>();
                    return ctx.make_expr(
                        span,
                        HirType::Array {
                            elem: Box::new(elem_ty),
                            size: ArraySize::Static(c),
                        },
                        HirExprKind::ArrayInit(elements),
                    );
                }
            }
        }
    }

    // Heap-backed fallback. A `headered` buffer carries the
    // `[capacity|length]` header a dynamic `T[]` is defined by, so that is the
    // type it takes: the same one the literal `[a, b, c]` takes into the same
    // slot, which is what lets `w.length` answer and a `T[]` parameter accept
    // it. Headerless, the answer is the owning pointer `HeapOwned<elem>` —
    // there is no length to read — and indexing flows through
    // `peel_pointer_element`, the static count preserved on the binding by
    // `promote_array_size` when the author spelled the shape out on the left.
    let ty = if headered {
        HirType::Array {
            elem: Box::new(elem_ty),
            size: ArraySize::Dynamic,
        }
    } else {
        HirType::HeapOwned(Box::new(elem_ty))
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::ArrayRepeat {
            value: Box::new(hir_value),
            count: Box::new(hir_count),
            uninit_ok: false,
            strategy: HirAllocStrategy::default(),
            // Stamped by `alloc_routing` alongside `strategy`; unresolved
            // until then.
            fill_byte: None,
            headered,
        },
    )
}

use axle_common::limits::{STACK_ARRAY_BYTES_THRESHOLD, STACK_ARRAY_MAX_COUNT};

/// Conservative purity check for the fill value. We only clone an
/// expression at sema time when re-evaluating it `N` times would
/// observe the same side effects (= none). Anything that calls a
/// function or reads a mutable binding falls through to the heap
/// path so semantics stay byte-for-byte equivalent.
fn is_side_effect_free(expr: &HirExpr) -> bool {
    matches!(
        expr.kind,
        HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::NullLiteral
    )
}

pub(crate) fn tuple_init(ctx: &mut LowerCtx, elements: &[AstExpression], span: Span) -> HirExpr {
    let hir_elems: Vec<HirExpr> = elements
        .iter()
        .map(|e| convert_expression(ctx, e))
        .collect();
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
    // Reading through a raw `ptr<T>` index is unchecked pointer
    // arithmetic — the same operation `index_access_lvalue` gates on
    // the write side, and legal only inside `unsafe`. Both directions
    // must gate: `unsafe` is erased before codegen (an `unsafe` block
    // lowers to a plain `HirStmtKind::Block`), so this is the only
    // place the confinement can be enforced at all.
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
    if let Some(shape) = vector_builtins::vec_shape(&receiver.ty) {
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
mod tests {
    use axle_ast::Mutability;
    use axle_hir::{BoundsCheckPolicy, HirLenSource, LocalId};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int_ast(v: i128) -> AstExpression {
        use axle_ast::{Expression, ExpressionKind, NodeId};
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn array_init_takes_first_element_type() {
        let mut ctx = LowerCtx::new();
        let e = array_init(&mut ctx, &[int_ast(1), int_ast(2), int_ast(3)], sp());
        let HirType::Array { elem, size } = &e.ty else {
            panic!("expected array");
        };
        assert_eq!(**elem, HirType::I32);
        assert!(matches!(size, ArraySize::Static(3)));
    }

    #[test]
    fn empty_array_is_unit_element() {
        let mut ctx = LowerCtx::new();
        let e = array_init(&mut ctx, &[], sp());
        let HirType::Array { elem, size } = &e.ty else {
            panic!();
        };
        assert_eq!(**elem, HirType::Unit);
        assert!(matches!(size, ArraySize::Static(0)));
    }

    #[test]
    fn tuple_init_types_each_element() {
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let b = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let e = tuple_init(&mut ctx, &[int_ast(1), b], sp());
        let HirType::Tuple(elems) = &e.ty else {
            panic!();
        };
        assert_eq!(elems.len(), 2);
        assert_eq!(elems[0], HirType::I32);
        assert_eq!(elems[1], HirType::Bool);
    }

    #[test]
    fn index_access_of_array_peels_element_type() {
        let mut ctx = LowerCtx::new();
        // Build `[1, 2, 3][0]`.
        let arr = array_init(&mut ctx, &[int_ast(1), int_ast(2), int_ast(3)], sp());
        let idx = literals::int_literal(&mut ctx, 0, sp());
        let elem_ty = match &arr.ty {
            HirType::Array { elem, .. } => (**elem).clone(),
            _ => HirType::Unit,
        };
        let e = ctx.make_expr(
            sp(),
            elem_ty,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(arr),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::default(),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        );
        assert_eq!(e.ty, HirType::I32);
    }

    /// `i32[3]` with a literal value should lower to `ArrayInit`
    /// (stack) rather than `ArrayRepeat` (heap), so tight loops
    /// don't pay a malloc per iteration.
    #[test]
    fn array_repeat_with_small_count_promotes_to_stack_array_init() {
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let value = int_ast(0);
        let count = Expression::new(ExpressionKind::IntLiteral(3), sp(), NodeId::new(0));
        let e = array_repeat(&mut ctx, &value, &count, sp());
        match &e.kind {
            HirExprKind::ArrayInit(elems) => {
                assert_eq!(elems.len(), 3, "should have cloned the value 3 times");
            }
            other => panic!("expected ArrayInit (stack), got {:?}", other),
        }
        assert!(
            matches!(e.ty, HirType::Array { .. }),
            "stack-promoted T[N] must carry HirType::Array, got {:?}",
            e.ty
        );
    }

    /// Regression guard: `bool[2_000_000]` would blow the
    /// Windows 1 MiB stack on entry. Must stay heap-backed.
    #[test]
    fn array_repeat_with_huge_count_stays_heap_owned() {
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let value = Expression::new(ExpressionKind::BoolLiteral(false), sp(), NodeId::new(0));
        let count = Expression::new(ExpressionKind::IntLiteral(2_000_000), sp(), NodeId::new(0));
        let e = array_repeat(&mut ctx, &value, &count, sp());
        match &e.ty {
            HirType::HeapOwned(_) => {}
            other => panic!("expected HeapOwned for huge array, got {:?}", other),
        }
        assert!(
            matches!(e.kind, HirExprKind::ArrayRepeat { .. }),
            "huge array must remain ArrayRepeat (heap), got {:?}",
            e.kind
        );
    }

    /// Regression guard: a non-primitive element type (e.g. a
    /// user class) doesn't have a known size at sema time; the
    /// stack-promotion heuristic must skip it and fall back to
    /// the heap path.
    #[test]
    fn array_repeat_with_non_primitive_element_stays_heap_owned() {
        // `String[2]` — String is not in the primitive_byte_size
        // table, so it must stay heap-backed.
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let value = Expression::new(
            ExpressionKind::StringLiteral("x".into()),
            sp(),
            NodeId::new(0),
        );
        let count = Expression::new(ExpressionKind::IntLiteral(2), sp(), NodeId::new(0));
        let e = array_repeat(&mut ctx, &value, &count, sp());
        assert!(
            matches!(e.kind, HirExprKind::ArrayRepeat { .. }),
            "non-primitive element should stay heap; got {:?}",
            e.kind
        );
    }

    #[test]
    fn array_repeat_returns_heap_owned_of_value_type() {
        // `T[count](value)` should lower to `HeapOwned<elem>` where
        // `elem` is the value's HIR type.
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let value = Expression::new(ExpressionKind::BoolLiteral(false), sp(), NodeId::new(0));
        let count = int_ast(1024);
        let e = array_repeat(&mut ctx, &value, &count, sp());
        match &e.ty {
            HirType::HeapOwned(inner) => assert_eq!(**inner, HirType::Bool),
            other => panic!("expected HeapOwned<Bool>, got {:?}", other),
        }
    }

    #[test]
    fn array_repeat_with_f32_target_retypes_fill_literal() {
        // `f32[100]` synthesises a `0.0` fill, which defaults to f64.
        // With the declared `f32` element threaded in as the target,
        // the constructor must produce `HeapOwned<f32>`, not f64 — the
        // `f32[100]` initializer regression.
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let value = Expression::new(ExpressionKind::FloatLiteral(0.0), sp(), NodeId::new(0));
        let count = int_ast(100);
        let e =
            array_repeat_with_target(&mut ctx, &value, &count, Some(&HirType::F32), false, sp());
        match &e.ty {
            HirType::HeapOwned(inner) => assert_eq!(**inner, HirType::F32),
            other => panic!("expected HeapOwned<f32>, got {:?}", other),
        }
    }

    #[test]
    fn array_repeat_with_i8_target_retypes_fill_literal() {
        // Same shape for narrow ints: `i8[100]`'s `0` fill defaults to
        // i32; the i8 target must re-type it so the element matches.
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let value = Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0));
        let count = int_ast(100);
        let e = array_repeat_with_target(&mut ctx, &value, &count, Some(&HirType::I8), false, sp());
        match &e.ty {
            HirType::HeapOwned(inner) => assert_eq!(**inner, HirType::I8),
            other => panic!("expected HeapOwned<i8>, got {:?}", other),
        }
    }

    /// Boundary: `count == STACK_ARRAY_MAX_COUNT (64)` with an 8-byte
    /// element (`i64`) totals exactly `STACK_ARRAY_BYTES_THRESHOLD`
    /// (512). The `<=` comparison must keep it on the stack
    /// (`ArrayInit`) — a regression to `<` would silently demote it to
    /// the heap.
    #[test]
    fn test_array_repeat_at_count_and_bytes_threshold_stays_stack() {
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        // An i64 literal fill (8 bytes) × 64 = 512 bytes = threshold.
        let value = int_ast(0);
        let count = Expression::new(ExpressionKind::IntLiteral(64), sp(), NodeId::new(0));
        let e =
            array_repeat_with_target(&mut ctx, &value, &count, Some(&HirType::I64), false, sp());
        match &e.kind {
            HirExprKind::ArrayInit(elems) => assert_eq!(elems.len(), 64),
            other => panic!("count==64 of i64 (512B) must stay stack, got {:?}", other),
        }
    }

    /// `headered` outranks stack promotion: a count and an element that would
    /// otherwise be promoted must still be the heap-with-header form, because
    /// the slot's free and bounds check read a `[capacity|length]` header a
    /// promoted buffer does not carry — and that buffer dangles once its frame
    /// pops. The promotion guard is the same one
    /// `test_array_repeat_at_count_and_bytes_threshold_stays_stack` pins, so
    /// the two together say the flag is what decides.
    #[test]
    fn test_array_repeat_headered_skips_stack_promotion() {
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let value = int_ast(0);
        let count = Expression::new(ExpressionKind::IntLiteral(64), sp(), NodeId::new(0));
        let e = array_repeat_with_target(&mut ctx, &value, &count, Some(&HirType::I64), true, sp());
        assert!(
            matches!(e.kind, HirExprKind::ArrayRepeat { .. }),
            "a headered repeat stays on the heap path, got {:?}",
            e.kind
        );
    }

    /// Boundary: `count == STACK_ARRAY_MAX_COUNT + 1 (65)` exceeds the
    /// count cap and must fall back to the heap (`ArrayRepeat`),
    /// regardless of the per-element byte total.
    #[test]
    fn test_array_repeat_above_count_threshold_is_heap() {
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let value = int_ast(0);
        let count = Expression::new(ExpressionKind::IntLiteral(65), sp(), NodeId::new(0));
        let e = array_repeat_with_target(&mut ctx, &value, &count, Some(&HirType::I8), false, sp());
        assert!(
            matches!(e.kind, HirExprKind::ArrayRepeat { .. }),
            "count==65 must spill to the heap, got {:?}",
            e.kind
        );
    }

    /// The third stack-promotion guard is purity: a non-literal fill
    /// (here an identifier read) is not side-effect-free, so even a tiny
    /// count must stay heap — cloning it N times at sema would change
    /// the number of observed evaluations.
    #[test]
    fn test_array_repeat_with_impure_fill_stays_heap() {
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        // Bind `seed : i32` so the identifier fill resolves to a Local
        // (non-literal → impure for promotion purposes).
        use crate::hir_builder::scope::{Symbol, SymbolKind};

        ctx.fn_ctx.scope.declare(
            "seed".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(0)),
                ty: HirType::I32,
                mutability: Mutability::Mutable,
            },
        );
        let value = Expression::new(
            ExpressionKind::Identifier("seed".into()),
            sp(),
            NodeId::new(0),
        );
        let count = Expression::new(ExpressionKind::IntLiteral(3), sp(), NodeId::new(0));
        let e = array_repeat(&mut ctx, &value, &count, sp());
        assert!(
            matches!(e.kind, HirExprKind::ArrayRepeat { .. }),
            "an impure fill must stay heap even at count==3, got {:?}",
            e.kind
        );
    }

    #[test]
    fn array_repeat_rejects_non_literal_count() {
        // `T[N]` requires a literal count; identifier expressions are
        // rejected at sema time.
        use axle_ast::{Expression, ExpressionKind, NodeId};

        let mut ctx = LowerCtx::new();
        let value = int_ast(0);
        let count = Expression::new(
            ExpressionKind::Identifier("dynamic_count".into()),
            sp(),
            NodeId::new(0),
        );
        let _ = array_repeat(&mut ctx, &value, &count, sp());
        assert!(
            !ctx.errors.is_empty(),
            "expected a sema diagnostic for non-literal repeat count"
        );
    }
}
