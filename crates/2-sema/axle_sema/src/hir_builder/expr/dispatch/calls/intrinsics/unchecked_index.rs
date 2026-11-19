//! `getUnchecked(arr, i)` / `setUnchecked(arr, i, v)` — the trusted,
//! bounds-guard-skipping array access intrinsics.
//!
//! These are the Axle counterpart of Rust's `slice::get_unchecked`: the caller
//! asserts `0 ≤ i < arr.length` and sema stamps [`BoundsCheckPolicy::Waived`] so
//! codegen emits a bare `inbounds` GEP with no `axle_panic_oob` guard. A wrong
//! index is out-of-bounds access with no diagnostic, so both are gated to an
//! `unsafe { … }` block (E0708) exactly like raw `ptr<T>` indexing.
//!
//! Both lower to an *ordinary* HIR node — a read to [`HirExprKind::Index`], a write
//! to [`HirExprKind::Assign`] through a [`HirLValue::Index`] — differing from a
//! checked `arr[i]` only in the stamped `check` field. Codegen needs no new path
//! (CONV-001): it reads the field it already reads.
//!
//! What `unsafe` licenses is the **runtime** guard, not the compile-time one. The
//! access still runs through `bounds::check_index_access`, the one place that
//! proves a constant index out of range (E0293) or entirely negative (E0294): an
//! unchecked `arr4[10]` is never the intention behind "I guarantee this dynamic
//! index", so the proof sema holds is reported rather than thrown away. Only the
//! checker's *policy* is discarded.
//!
//! **Ownership.** Skipping the bounds guard does not skip the element-ownership
//! bookkeeping, nor weaken it: every rewrite that does it keys on node *shape* and
//! is blind to [`BoundsCheckPolicy`]. A `setUnchecked` is the same `Assign` →
//! [`HirLValue::Index`] node as `arr[i] = v`, and a bound `getUnchecked` read is the
//! same `Index` projection as `let x = arr[i]`, so `refcount_balance` and
//! `drop_insertion` do here what they do for the checked spelling. That symmetry is
//! why the module carries **no** element-type gate: a cross-buffer move of an owned
//! element (`dst[j] = src[i]`) aliases one object into two owning slots and is freed
//! twice in safe code with no `unsafe` in sight, so refusing its unchecked spelling
//! would send the user to the spelling that crashes.

use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::build::NodeBuilder;
use axle_hir::{
    AccessBytes, BoundsCheckPolicy, HirAssignExpr, HirExpr, HirExprKind, HirIndexExpr, HirLValue,
    HirLenSource, HirType, IndexSignedness, PassId, Reason, Stamped,
};

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::bounds::check_index_access;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::access_grp::access::require_integer_index;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::wrap_implicit_widening;

/// Reserved intrinsic name for the unchecked read.
pub(crate) const GET_UNCHECKED: &str = "getUnchecked";
/// Reserved intrinsic name for the unchecked write.
pub(crate) const SET_UNCHECKED: &str = "setUnchecked";

/// Whether `name` is one of the two intrinsic names this module intercepts.
///
/// The interception is by name and runs before any user function is looked
/// up, so a user declaration under either name could never be called. Pass 1
/// (`preregister_ids`) asks this at the declaration and refuses it there
/// (E0003), the way a prelude name is refused — one owner for the list, so
/// the declaration gate and the call gate cannot name different sets.
pub(crate) fn is_reserved_intrinsic_name(name: &str) -> bool {
    matches!(name, GET_UNCHECKED | SET_UNCHECKED)
}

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
    require_integer_index(ctx, &idx, span);
    // The stored/read element type is the receiver's peeled element. A
    // non-indexable receiver degrades to `Unit` (the same leniency as a
    // checked `arr[i]`), so a downstream assignability check still fires.
    let elem = receiver
        .ty
        .peel_indexable()
        .cloned()
        .unwrap_or(HirType::Unit);
    // The checker runs for its diagnostics alone: a constant index it can
    // prove out of range or negative is a program error whether or not the
    // runtime guard is wanted. Its verdict on the guard is dropped — the
    // caller asked for `Waived`, and gets it below unconditionally.
    let _ = check_index_access(
        &receiver,
        &idx,
        &ctx.fn_ctx.bounds_scope,
        &mut ctx.errors,
        span,
    );

    if is_get {
        Some(lower_unchecked_get(ctx, receiver, idx, elem, span))
    } else {
        Some(lower_unchecked_set(
            ctx, receiver, idx, elem, &args[2], span,
        ))
    }
}

/// `getUnchecked(arr, i)` → a bounds-`Waived` [`HirExprKind::Index`] read,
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
            // A placeholder, not a verdict: `hir_analyses::index_signedness`
            // re-stamps every index node once the function is lowered, and
            // codegen's `zext` / `sext` choice reads that stamp (CONV-001).
            idx_signedness: IndexSignedness::default(),
            check: Stamped::new(
                BoundsCheckPolicy::Waived,
                PassId::Lowering,
                Reason::AuthorWaived,
            ),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        }),
    )
}

/// `setUnchecked(arr, i, v)` → an [`HirExprKind::Assign`] through a
/// bounds-`Waived` index lvalue. The value is width-checked against the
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
        // Re-stamped by `hir_analyses::index_signedness`, which walks lvalue
        // index targets as well as reads; the default is not what codegen
        // ends up reading.
        idx_signedness: IndexSignedness::default(),
        check: Stamped::new(
            BoundsCheckPolicy::Waived,
            PassId::Lowering,
            Reason::AuthorWaived,
        ),
        // An `unsafe` unchecked store: the guard is gone by the caller's own
        // assertion, so there is no length for anything to read.
        len_source: HirLenSource::Unknown,
        bytes: AccessBytes::default(),
    };
    // Typed from the **element**, as a checked `arr[i] = v` is typed from its
    // lvalue (`expr::assignment`). Codegen hands this type to `typed_store`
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

#[cfg(test)]
mod tests {
    use crate::error::{ErrorCode, SemanticError};
    use crate::tests::analyze_code;

    fn codes(errs: &[SemanticError]) -> Vec<ErrorCode> {
        errs.iter().map(|e| e.code).collect()
    }

    /// A top-level `fn` under an intrinsic's name is refused at the
    /// declaration (E0003), not shadowed at its calls: the call site resolves
    /// the name to the intrinsic before any user function is consulted.
    #[test]
    fn test_declaring_get_unchecked_is_a_reserved_name_error() {
        let src = "\
fn getUnchecked(x : i32) : i32 { return x + 1; }
fn main() : i32 { return 0; }";
        let errs = analyze_code(src).expect_err("reserved name must be rejected");
        assert!(codes(&errs).contains(&ErrorCode::E0003), "{errs:?}");
        assert!(!codes(&errs).contains(&ErrorCode::E0708), "{errs:?}");
    }

    /// The write intrinsic is reserved the same way as the read.
    #[test]
    fn test_declaring_set_unchecked_is_a_reserved_name_error() {
        let src = "\
fn setUnchecked(x : i32) : i32 { return x; }
fn main() : i32 { return 0; }";
        let errs = analyze_code(src).expect_err("reserved name must be rejected");
        assert!(codes(&errs).contains(&ErrorCode::E0003), "{errs:?}");
    }

    /// A plain-value element is the surface the intrinsics exist for and
    /// stays accepted — the gate must not over-reach onto scalars.
    #[test]
    fn test_get_unchecked_on_scalar_element_is_accepted() {
        let src = "\
fn main() : i32 {
    let arr : i64[] = new i64[4];
    let mut v : i64 = 0;
    unsafe {
        setUnchecked(arr, 1, 7);
        v = getUnchecked(arr, 1);
    }
    return v as i32;
}";
        analyze_code(src).expect("scalar unchecked access must be accepted");
    }
}
