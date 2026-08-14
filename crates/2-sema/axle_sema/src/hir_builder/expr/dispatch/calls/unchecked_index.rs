//! `getUnchecked(arr, i)` / `setUnchecked(arr, i, v)` — the trusted,
//! bounds-guard-skipping array access intrinsics.
//!
//! These are the Axle counterpart of Rust's `slice::get_unchecked`: the
//! caller asserts `0 ≤ i < arr.length` and sema stamps
//! [`BoundsCheckPolicy::Elided`] so codegen emits a bare `inbounds` GEP
//! with no `axle_panic_oob` guard. A wrong index is out-of-bounds memory
//! access with no diagnostic, so both are gated to an `unsafe { … }`
//! block (E0708) exactly like raw `ptr<T>` indexing.
//!
//! Both lower to an *ordinary* HIR node — a read to
//! [`HirExprKind::Index`], a write to [`HirExprKind::Assign`] through a
//! [`HirLValue::Index`] — differing from a checked `arr[i]` only in the
//! stamped `check` field. Codegen needs no new path (CONV-001): it reads
//! the field it already reads.
//!
//! **Ownership caveat.** Skipping the bounds guard does *not* skip the
//! element-ownership bookkeeping. A `setUnchecked` produces the same
//! `Assign` → [`HirLValue::Index`] node as a checked `arr[i] = v`, so the
//! element-ownership rewrites (`insert_element_incs` /
//! `insert_reclaim_and_mark_moves`) still fire: they key on node *shape* —
//! an index store whose value is a bare `Param` of a `Shared`/owned type —
//! and are blind to [`BoundsCheckPolicy`]. An unchecked param-store insert
//! thus keeps its balancing `RefcountInc`; the two intrinsics differ from a
//! checked access by the elided bounds trap alone.
//!
//! The genuine double-free hazard is on the *read/return* and
//! *buffer-move* side, not the param-store side: a `getUnchecked` read
//! returned as a co-owned element, or a move between two buffers, transfers
//! ownership the shape-driven rewrites do not see. Verified empirically — a
//! tried-and-reverted `getUnchecked` in `ArrayList` `get` / `__growTo`
//! double-freed `Shared<T>` elements, so those stay plain checked `arr[i]`.
//! The stdlib sort core is nonetheless safe: its methods are generic
//! `carried_body` functions that `refcount_balance` / `drop_insertion`
//! skip, compiled against a non-refcounted `TypeParam(0)`, so no inc/dec is
//! ever baked in for any `T` — regardless of how `__insertionSort` shifts
//! elements directly.

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::build::NodeBuilder;
use axle_hir::{
    BoundsCheckPolicy, HirAssignExpr, HirExpr, HirExprKind, HirIndexExpr, HirLValue, HirType,
    IndexSignedness,
};

use crate::hir_builder::expr::dispatch::calls::wrap_implicit_widening;

/// Reserved intrinsic name for the unchecked read.
pub(crate) const GET_UNCHECKED: &str = "getUnchecked";
/// Reserved intrinsic name for the unchecked write.
pub(crate) const SET_UNCHECKED: &str = "setUnchecked";

/// Recognise and lower `getUnchecked` / `setUnchecked`. Returns `None`
/// for any other callee so the normal free-function cascade runs.
pub(crate) fn try_unchecked_access(
    ctx: &mut LowerCtx,
    name: &str,
    args: &[AstExpression],
    span: Span,
) -> Option<HirExpr> {
    let is_get = match name {
        GET_UNCHECKED => true,
        SET_UNCHECKED => false,
        _ => return None,
    };
    // Confine the unchecked surface to `unsafe { … }` — a mis-computed
    // index here is a silent OOB read/write, the same hazard as a raw
    // `ptr<T>` deref (E0707).
    if !ctx.in_unsafe() {
        ctx.err(SemanticError::unchecked_index_outside_unsafe(name, span));
        ctx.walk_args_for_errors(args);
        return Some(ctx.make_error(span, HirType::Unit));
    }
    let want = if is_get { 2 } else { 3 };
    if args.len() != want {
        ctx.err(SemanticError::wrong_argument_count(want, args.len(), span));
        ctx.walk_args_for_errors(args);
        return Some(ctx.make_error(span, HirType::Unit));
    }

    let receiver = convert_expression(ctx, &args[0]);
    let idx = convert_expression(ctx, &args[1]);
    crate::hir_builder::expr::access_grp::access::require_integer_index(ctx, &idx, span);
    // The stored/read element type is the receiver's peeled element. A
    // non-indexable receiver degrades to `Unit` (the same leniency as a
    // checked `arr[i]`), so a downstream assignability check still fires.
    let elem = receiver
        .ty
        .peel_indexable()
        .cloned()
        .unwrap_or(HirType::Unit);

    if is_get {
        Some(lower_unchecked_get(ctx, receiver, idx, elem, span))
    } else {
        Some(lower_unchecked_set(
            ctx, receiver, idx, elem, &args[2], span,
        ))
    }
}

/// `getUnchecked(arr, i)` → a bounds-`Elided` [`HirExprKind::Index`] read,
/// identical to `arr[i]` but for the skipped bounds trap.
fn lower_unchecked_get(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    idx: HirExpr,
    elem: HirType,
    span: Span,
) -> HirExpr {
    ctx.make_expr(
        span,
        elem,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            idx_signedness: IndexSignedness::default(),
            check: BoundsCheckPolicy::Elided,
            len_source: axle_hir::HirLenSource::Unknown,
        }),
    )
}

/// `setUnchecked(arr, i, v)` → an [`HirExprKind::Assign`] through a
/// bounds-`Elided` index lvalue. The value is width-checked against the
/// element type (mirror of a checked `arr[i] = v`).
fn lower_unchecked_set(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    idx: HirExpr,
    elem: HirType,
    value_ast: &AstExpression,
    span: Span,
) -> HirExpr {
    let mut value = convert_expression(ctx, value_ast);
    if !matches!(elem, HirType::Unit)
        && !ctx.is_assignable_in(&value.ty, &elem, AssignContext::CallArgument)
    {
        ctx.err_argument_mismatch(&value.ty, &elem, value.span);
    } else {
        wrap_implicit_widening(ctx.node_ids(), &mut value, &elem);
    }
    let target = HirLValue::Index {
        receiver: Box::new(receiver),
        idx: Box::new(idx),
        idx_signedness: IndexSignedness::default(),
        check: BoundsCheckPolicy::Elided,
        // An `unsafe` unchecked store: the guard is gone by the caller's own
        // assertion, so there is no length for anything to read.
        len_source: axle_hir::HirLenSource::Unknown,
    };
    // Typed from the **element**, as a checked `arr[i] = v` is typed from its
    // lvalue (`expr::assignment::lower`). Codegen hands this type to `typed_store`
    // and reads it twice: the TBAA tree keys on it, and `Unit` classifies as
    // `AliasClass::Unknown`, which attaches no tag at all; and
    // `array_storage::widen_to_storage` decides the `i1 -> i8` widening from it, so
    // a `bool` element reached its byte slot at `i1` width with seven bits the
    // LangRef leaves undefined.
    ctx.make_expr(
        span,
        elem,
        HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(value),
        }),
    )
}
