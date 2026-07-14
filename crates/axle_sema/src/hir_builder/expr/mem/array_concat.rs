//! Array spread & concatenation lowering — `[a, ...b, c]`, `a + b`,
//! `a.concat(b)` → [`HirExprKind::ArrayConcat`].
//!
//! The single path all three surfaces converge on ([`build_array_concat`]):
//! the spread-literal lowering ([`super::collections::array_init_with_target`]),
//! the `+` operator (`super::super::route_add`), and the `.concat` method
//! each pre-lower their segments and hand them here. This module runs the
//! three concat checks (E0736 / E0001 / E0737) and stamps `copy_inc`, which
//! codegen reads for the per-slot `Shared<U>` `RefcountInc` (CONV-001).

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::{ArraySize, HirArraySegment, HirExpr, HirExprKind, HirType, TypeId};

use super::collections::{is_scalar_elem, is_trait_object};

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
    segments: Vec<HirArraySegment>,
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
            let first = ctx.pretty_type(&elem);
            let found = ctx.pretty_type(seg_ty);
            ctx.err(SemanticError::array_heterogeneous(&first, &found, span));
        }
    }

    // Copy-ownership disposition (§3.3) → `copy_inc`.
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
    ctx.make_expr(
        span,
        ty,
        HirExprKind::ArrayConcat {
            segments,
            strategy: axle_hir::HirAllocStrategy::default(),
            copy_inc,
            atomicity: axle_hir::RefcountAtomicity::default(),
        },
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
