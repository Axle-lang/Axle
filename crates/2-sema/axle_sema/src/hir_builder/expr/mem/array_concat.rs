//! Array spread & concatenation lowering — `[a, ...b, c]`, `a + b`,
//! `a.concat(b)` → [`HirExprKind::ArrayConcat`].
//!
//! The single path all three surfaces converge on ([`build_array_concat`]):
//! the spread-literal lowering ([`super::collections::array_init_with_target`]),
//! the `+` operator (`super::super::route_add`), and the `.concat` method
//! each pre-lower their segments and hand them here. This module runs the
//! three concat checks (E0736 / E0001 / E0737) and stamps `copy_inc`, which
//! codegen reads for the per-slot `Shared<U>` `RefcountInc` (CONV-001).

use std::mem;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    ArraySize, HirAllocStrategy, HirArraySegment, HirBlock, HirExpr, HirExprKind, HirStmt,
    HirStmtKind, HirType, HirVariableDecl, RefcountAtomicity, TypeId,
};

use super::collections::{is_scalar_elem, is_trait_object};
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// Debug name for a synthesised spread-source temp (see
/// [`materialise_fresh_spread_sources`]). Names are cosmetic — the
/// `LocalId` is the table key — so one shared name is fine.
const SPREAD_SRC_TMP_NAME: &str = "__spread_src";
/// Debug name for the temp that binds a wrapped concat's own result so the
/// enclosing block's tail reads a plain local rather than the concat node.
const CONCAT_RESULT_TMP_NAME: &str = "__concat_result";

/// Build an `ArrayConcat` from already-lowered segments. Runs the three
/// concat checks and stamps `copy_inc`:
///
/// - **operand kind** (E0736): every [`HirArraySegment::Spread`] source
///   must be an array (a genuine `T[]` or a heap array buffer).
/// - **homogeneity** (E0001): the result element type is the first
///   segment's; every spread source's element type must be identical to it
///   (a bulk copy cannot widen per element), and every plain element must
///   be assignable to it (a single value codegen widens to storage).
/// - **copy-ownership** (E0737): a non-shared owned element type (a class
///   instance, an `own` heap value) cannot be copied without creating two
///   owners → double free. `copy_inc` is `Some(class)` for a `Shared<U>`
///   element (co-own: one `RefcountInc` per copied slot, balanced by the
///   result array's per-slot `RefcountDec` at scope exit), else `None`.
///
/// The result is `Array { elem, Dynamic }`; `strategy` is left at its
/// default for `alloc_routing::decide_array_concat` to finalise.
pub(crate) fn build_array_concat(
    ctx: &mut LowerCtx,
    mut segments: Vec<HirArraySegment>,
    span: Span,
) -> HirExpr {
    // Resolve each segment's element type, emitting E0736 for a spread
    // whose source is not an array. A missing element type (bad spread or
    // an already-errored operand) taints the whole node.
    let elem_tys: Vec<Option<HirType>> = segments
        .iter()
        .map(|seg| segment_elem_ty(ctx, seg, span))
        .collect();
    let Some(elem) = elem_tys.iter().flatten().next().cloned() else {
        // Every segment failed to yield an element type (all bad spreads
        // or already-errored); a diagnostic was already emitted.
        return ctx.make_error(span, HirType::Error);
    };
    if matches!(elem, HirType::Error) {
        return ctx.make_error(span, HirType::Error);
    }

    // Homogeneity: a spread source must match `elem` exactly (bulk copy),
    // a plain element must be assignable to it (single-value widening).
    for (seg, seg_ty) in segments.iter().zip(elem_tys.iter()) {
        let Some(seg_ty) = seg_ty else { continue };
        let ok = match seg {
            HirArraySegment::Spread(_) => *seg_ty == elem,
            HirArraySegment::One(_) => ctx.is_assignable_in(seg_ty, &elem, AssignContext::MatchArm),
        };
        if !ok {
            let expected = ctx.pretty_type(&elem);
            let found = ctx.pretty_type(seg_ty);
            ctx.err(SemanticError::array_heterogeneous(&expected, &found, span));
        }
    }

    // The element type's copy-ownership disposition decides `copy_inc`.
    let copy_inc = match classify_copy_inc(ctx, &elem) {
        Ok(inc) => inc,
        Err(()) => {
            let elem_str = ctx.pretty_type(&elem);
            ctx.err(SemanticError::array_copy_owned_element(&elem_str, span));
            return ctx.make_error(span, HirType::Error);
        }
    };

    let ty = HirType::Array {
        elem: Box::new(elem),
        size: ArraySize::Dynamic,
    };

    // A fresh-rvalue operand with no binding leaks the co-owning `+1` codegen
    // emits for it, because `drop_insertion` never gives it a balancing `-1`:
    //  - a fresh **spread** source (`makeArray()`, a nested concat) leaks both
    //    its buffer and each slot's copy `+1`;
    //  - a fresh **plain** `Shared<U>` element (`new shared Node()`, a call
    //    returning a new owner) leaks its own copy `+1` — codegen co-owns every
    //    plain slot with a `RefcountInc` (`copy_inc`), but the temporary has no
    //    scope-exit `RefcountDec` to match it.
    // Materialise each such operand into a `let` temp so the ordinary scope
    // teardown releases it (source/element `+1`, copy `+1`, temp free `-1` ⇒
    // the result owns `+1`, balanced by its own teardown). Only provably fresh
    // rvalues are lifted — an existing `let`-local / param / field operand
    // keeps its own single owner and is left as a genuine copy.
    let temp_decls = materialise_fresh_owned_operands(ctx, &mut segments, copy_inc.is_some(), span);

    let concat = ctx.make_expr(
        span,
        ty.clone(),
        HirExprKind::ArrayConcat {
            segments,
            strategy: HirAllocStrategy::default(),
            copy_inc,
            atomicity: RefcountAtomicity::default(),
        },
    );
    if temp_decls.is_empty() {
        return concat;
    }
    wrap_concat_in_scope(ctx, temp_decls, concat, ty, span)
}

/// `true` when a spread source is a fresh heap-array rvalue this scope must
/// free: a `Call` result, a nested `ArrayConcat`, or a synthetic concat
/// **scope-wrapper** (see [`is_wrapped_fresh_concat`]) — each of dynamic
/// `T[]` shape. All allocate a fresh buffer no other binding owns — freeing
/// them is the exact discipline `let x = makeArray()` already rides.
/// Deliberately excludes place-reads (`Local` / `Param` / `Field` / `Index`
/// — an existing owner) and control-flow forms (`Ternary` / `Match` — may
/// yield an existing local), so a lifted temp can never double-free a buffer
/// another owner frees.
fn spread_source_is_fresh_rvalue(s: &HirExpr) -> bool {
    let is_fresh_kind = matches!(
        s.kind,
        HirExprKind::Call(_) | HirExprKind::ArrayConcat { .. }
    ) || is_wrapped_fresh_concat(s);
    is_fresh_kind
        && matches!(
            s.ty,
            HirType::Array {
                size: ArraySize::Dynamic,
                ..
            }
        )
}

/// `true` when `s` is the value-block [`wrap_concat_in_scope`] produces around
/// a concat with fresh sources: a block whose tail yields a `Local` bound, as
/// this block's **last** statement, to a fresh `ArrayConcat`. That local is
/// moved out of the block (its result), so the concat buffer it names is a
/// fresh rvalue no other binding frees — lifting it into a source temp and
/// freeing it once is balanced, exactly like a bare `ArrayConcat` source.
///
/// This is why a chained concat with an inner fresh operand (`a + makeArray()
/// + c`, lowered `(a + makeArray()) + c`) does not leak: `route_add` wraps the
/// inner `a + makeArray()` in this block, and the outer concat sees the
/// wrapper here — matching it, lifting it, and freeing it — instead of
/// treating the block as an opaque non-fresh source (which left its buffer,
/// and each `Shared<U>` slot's `copy_inc`, unreleased).
///
/// The match is deliberately narrow — the tail local must be bound to an
/// `ArrayConcat` **within this block's own last statement** — so a *user*
/// block yielding a pre-existing owner (`{ …; existingArray }`, whose result
/// local is bound in an enclosing scope, not here) is **not** matched: lifting
/// and freeing that would double-free the owner's buffer.
fn is_wrapped_fresh_concat(s: &HirExpr) -> bool {
    let HirExprKind::Block(block) = &s.kind else {
        return false;
    };
    let Some(HirExpr {
        kind: HirExprKind::Local(result_id),
        ..
    }) = block.result.as_deref()
    else {
        return false;
    };
    matches!(
        block.stmts.last().map(|st| &st.kind),
        Some(HirStmtKind::VariableDecl(decl))
            if decl.local == *result_id
                && matches!(
                    decl.init.as_ref().map(|i| &i.kind),
                    Some(HirExprKind::ArrayConcat { .. })
                )
    )
}

/// `true` when a plain [`HirArraySegment::One`] element is a fresh owned
/// `Shared<U>` rvalue with no binding — a `new shared` allocation, or a call
/// that returns a new owner. Codegen co-owns every plain slot with a
/// `copy_inc` `RefcountInc`; for such a temporary that inc is unbalanced (no
/// scope-exit `RefcountDec`), so the element is materialised into a `let` temp
/// whose own teardown dec balances the copy. Caller gates this on the element
/// type actually being co-owning (`copy_inc.is_some()`). A place-read
/// (`Local` / `Param` / `Field` / `Index`) is an existing owner and is left as
/// a genuine copy, balanced by that owner's own scope dec.
fn plain_element_is_fresh_owned(e: &HirExpr) -> bool {
    matches!(e.kind, HirExprKind::SharedAlloc(_) | HirExprKind::Call(_))
}

/// Replace each fresh-rvalue operand — a [`HirArraySegment::Spread`] source
/// ([`spread_source_is_fresh_rvalue`]) or, when the element type co-owns
/// (`co_owning_element`), a fresh plain [`HirArraySegment::One`] `Shared<U>`
/// element ([`plain_element_is_fresh_owned`]) — with a read of a synthesised
/// `let` temp bound to it, returning the temp declarations (in segment order).
/// An empty result means no operand needed lifting.
fn materialise_fresh_owned_operands(
    ctx: &mut LowerCtx,
    segments: &mut [HirArraySegment],
    co_owning_element: bool,
    span: Span,
) -> Vec<HirStmt> {
    let mut decls = Vec::new();
    for seg in segments.iter_mut() {
        // Both variants are named (no wildcard): a new `HirArraySegment` must
        // force a lift/keep decision here instead of being silently kept.
        let src = match seg {
            HirArraySegment::Spread(s) if spread_source_is_fresh_rvalue(s) => s,
            HirArraySegment::One(e) if co_owning_element && plain_element_is_fresh_owned(e) => e,
            HirArraySegment::Spread(_) | HirArraySegment::One(_) => continue,
        };
        let ty = src.ty.clone();
        let id = ctx.alloc_local_id();
        ctx.push_local(id, SPREAD_SRC_TMP_NAME, ty.clone(), span);
        let local_read = ctx.make_expr(span, ty.clone(), HirExprKind::Local(id));
        let source = mem::replace(src, local_read);
        decls.push(HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: id,
                name: SPREAD_SRC_TMP_NAME.to_string(),
                ty,
                init: Some(source),
                mutability: Mutability::Mutable,
            }),
            span,
        ));
    }
    decls
}

/// Wrap `concat` in a value-block that first materialises the source temps,
/// then binds the concat result to its own temp and yields *that* local. The
/// plain-local tail is what lets `drop_insertion` free the source temps (a
/// concat COPIES its sources, so they do not escape through its result) while
/// the result itself is moved out of the block as its value.
fn wrap_concat_in_scope(
    ctx: &mut LowerCtx,
    mut decls: Vec<HirStmt>,
    concat: HirExpr,
    ty: HirType,
    span: Span,
) -> HirExpr {
    let result_id = ctx.alloc_local_id();
    ctx.push_local(result_id, CONCAT_RESULT_TMP_NAME, ty.clone(), span);
    decls.push(HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: result_id,
            name: CONCAT_RESULT_TMP_NAME.to_string(),
            ty: ty.clone(),
            init: Some(concat),
            mutability: Mutability::Mutable,
        }),
        span,
    ));
    let tail = ctx.make_expr(span, ty.clone(), HirExprKind::Local(result_id));
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Block(Box::new(HirBlock::with_result(decls, tail, span))),
    )
}

/// The element type contributed by one concat segment: a plain element's
/// own type, or a spread source's array element type. Emits **E0736** and
/// returns `None` when a spread source is not an array.
fn segment_elem_ty(ctx: &mut LowerCtx, seg: &HirArraySegment, span: Span) -> Option<HirType> {
    match seg {
        HirArraySegment::One(e) => Some(e.ty.clone()),
        HirArraySegment::Spread(s) => {
            if matches!(s.ty, HirType::Error) {
                return None;
            }
            match array_source_elem(&s.ty) {
                Some(elem) => Some(elem.clone()),
                None => {
                    let found = ctx.pretty_type(&s.ty);
                    ctx.err(SemanticError::spread_operand_not_array(&found, span));
                    None
                }
            }
        }
    }
}

/// The element type of an array-buffer value usable as a spread / concat
/// source, or `None` when the value is not an array. Accepts a genuine
/// `Array { .. }` **and** a heap array buffer (`malloc<T>(n)` produces a
/// `HeapOwned<T>`, indexed and length-read exactly like a `T[]`) — the same
/// permissiveness `arr[i]` / `arr.length` already grant via
/// [`HirType::peel_indexable`]. A raw `ptr<T>` is excluded (no length
/// header), as are scalars / strings / non-array values.
pub(crate) fn array_source_elem(ty: &HirType) -> Option<&HirType> {
    if matches!(ty, HirType::Ptr(_)) {
        return None;
    }
    // A scalar `string` value — bare or behind a pointer wrapper
    // (`Borrow<String>` / `HeapOwned<String>` / …) — is not a `String[]`
    // array: its addressable root is `String`, never `Array`. Without this
    // guard `peel_indexable` hands `Some(String)` back for a `Borrow<String>`
    // (its pointer-indexing model), mis-routing `+` / `.concat` on a string
    // into array-concat — which would read the string's bytes as a headered
    // `String[]` (`ptr - ARRAY_HEADER_SIZE` on a bufferless value = heap
    // corruption). A genuine `String[]` peels to `Array`, so it is unaffected.
    if matches!(ty.peel_to_addressable_root(), HirType::String) {
        return None;
    }
    ty.peel_indexable()
}

/// Copy-ownership disposition for a concat element type. `Ok(None)` for a
/// plain byte/pointer copy (scalar / borrowed `string` / trait object),
/// `Ok(Some(class))` for a `Shared<U>` element (co-own — one `RefcountInc`
/// per copied slot), and `Err(())` for a non-shared owned element that a
/// copy would double-own (E0737 at the caller).
fn classify_copy_inc(ctx: &LowerCtx, elem: &HirType) -> Result<Option<TypeId>, ()> {
    if is_scalar_elem(elem) || matches!(elem, HirType::String) || is_trait_object(ctx, elem) {
        return Ok(None);
    }
    if matches!(elem, HirType::HeapShared(_)) {
        // A `Shared<U>` element: `U` is always a class, so `peel_class_id`
        // yields the co-owned class. A shared-of-non-class has no drop
        // discipline to balance and is not producible, so treat an absent
        // class as a reject rather than mint a bogus id.
        return elem.peel_class_id().map(Some).ok_or(());
    }
    Err(())
}
