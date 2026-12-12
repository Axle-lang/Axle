//! Narrowing invalidation on a write.
//!
//! One responsibility: when a place is assigned, drop every flow-sensitive
//! fact an earlier guard proved about it. Three independent scopes carry
//! such facts — integer range (`bounds_scope`), non-nullness
//! (`null_scope`), and `is`-narrowed runtime class (`type_scope`) — and a
//! write can invalidate any of them.
//!
//! Entry: [`invalidate_narrowing`], the single choke-point every reassigning
//! lowering routes through. Exit: the scopes hold only facts that still
//! stand. Every drop here is one-directional — it can turn a would-be
//! elision back into a runtime-guarded access, never the reverse — so a
//! missed invalidation is unsound and a spurious one is merely slower.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

use crate::hir_builder::bounds::PlaceKey;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::null_scope::NullKey;
use crate::hir_builder::type_scope::TypeKey;

/// Single invalidation choke-point every reassigning lowering routes
/// through, so the narrowing-reset policy is value-semantic rather than
/// split by syntactic form (plain `=` versus compound / inc-dec).
/// `value` is the assigned RHS when there is one (`x = v`, `x += v`) and
/// `None` for `x++` / `x--` (no null-producing value). For compound and
/// inc-dec both calls are no-ops on well-typed programs — their
/// targets are numeric, never an `is`-narrowed class binding nor a
/// null-producing value — so this is behaviour-preserving and closes
/// the soundness gap should operator overloading or a nullable-numeric
/// path ever let a compound rebind or null a binding.
pub(super) fn invalidate_narrowing(ctx: &mut LowerCtx, lv: &HirLValue, value: Option<&HirExpr>) {
    if let Some(v) = value {
        invalidate_null_narrowing(ctx, lv, v);
    }
    invalidate_type_narrowing(ctx, lv);
    invalidate_bounds_narrowing(ctx, lv, value);
}

/// Reassigning a `Local` / `Param` drops any integer-range narrowing proven
/// for it earlier in this scope (`if (i >= 0 && i < n)` …): the binding now
/// holds a different value, so an index-bounds proof built on the old range is
/// stale. Without this drop, `if (i >= 0 && i < n) { i = k; a[i] }` would
/// elide `a[i]` against `[0, n)` even though `i` is now `k` — a silent
/// out-of-bounds read. The drop is purely conservative: it can only turn a
/// would-be elision back into a runtime-guarded access, never the reverse,
/// so no valid program is rejected and no runtime trap is lost.
///
/// The `Param` arm is what licenses narrowing one at all: `while (n > 0)`
/// proves `n > 0` at the top of each iteration and nothing after the
/// `n = n / 10` inside it.
fn invalidate_bounds_narrowing(ctx: &mut LowerCtx, lv: &HirLValue, _value: Option<&HirExpr>) {
    let key = match lv {
        HirLValue::Local(id) => PlaceKey::Local(id.0),
        HirLValue::Param(id) => PlaceKey::Param(id.0),
        _ => return,
    };
    ctx.fn_ctx.bounds_scope.invalidate_place(key);
}

/// Reassigning a `Local` / `Param` to a possibly-null value invalidates
/// any `x != null` narrowing proven earlier in this scope; without this
/// a later `x.field` would be accepted on a now-null value (a null
/// dereference with no diagnostic). A provably non-null RHS leaves an
/// existing narrowing intact — the binding stays non-null — so valid
/// `if (x != null) { x = otherNonNull; x.field }` is not rejected.
pub(super) fn invalidate_null_narrowing(ctx: &mut LowerCtx, lv: &HirLValue, value: &HirExpr) {
    let key = match lv {
        HirLValue::Local(id) => NullKey::Local(*id),
        HirLValue::Param(id) => NullKey::Param(*id),
        _ => return,
    };
    let may_be_null =
        matches!(value.ty, HirType::Nullable(_)) || matches!(value.kind, HirExprKind::NullLiteral);
    if may_be_null {
        ctx.fn_ctx.null_scope.clear_non_null(key);
    }
}

/// Reassigning a `Local` / `Param` invalidates any `is`-narrowing proven
/// earlier in this scope: the binding may now hold a value of a different
/// subclass, so a later member access must resolve against the declared
/// type again. Unlike null-narrowing (cleared only on a possibly-null
/// RHS), **any** reassignment drops the type proof — the new value's
/// runtime class is not tracked.
pub(super) fn invalidate_type_narrowing(ctx: &mut LowerCtx, lv: &HirLValue) {
    let key = match lv {
        HirLValue::Local(id) => TypeKey::Local(*id),
        HirLValue::Param(id) => TypeKey::Param(*id),
        _ => return,
    };
    ctx.fn_ctx.type_scope.clear(key);
}
