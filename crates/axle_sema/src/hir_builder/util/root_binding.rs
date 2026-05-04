//! Resolve the root `Local` / `Param` binding behind a chain of
//! field / index / deref / addr-of projections.
//!
//! Used by ownership-tracking passes (`slot_class`, `ownership::mutate`)
//! to attribute mutations and address-takes to the underlying slot.
//! Field / Index / Deref / AddrOf are walked transparently;
//! pure-value expressions (`IntLiteral`, `Call`, …) bottom out as
//! `None`.

use axle_hir::{HirExpr, HirExprKind, HirLValue};

/// Root binding of a projection chain — the `Local` / `Param` slot
/// the chain ultimately reads or writes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RootBinding {
    Param(u32),
    Local(u32),
}

/// Walk a [`HirLValue`] down to its root [`RootBinding`]. Returns
/// `None` when the chain bottoms out on `Error` or on a value
/// expression that doesn't trace back to a slot.
pub(crate) fn root_binding_of_lvalue(lv: &HirLValue) -> Option<RootBinding> {
    match lv {
        HirLValue::Param(id) => Some(RootBinding::Param(id.0)),
        HirLValue::Local(id) => Some(RootBinding::Local(id.0)),
        HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
            root_binding_of_expr(receiver)
        }
        HirLValue::Deref(inner) => root_binding_of_expr(inner),
        HirLValue::Error => None,
    }
}

/// Walk a [`HirExpr`] down to its root [`RootBinding`]. Same shape
/// as [`root_binding_of_lvalue`] for the projections that reach an
/// underlying slot through value expressions (Field, Index, Deref,
/// AddrOf).
pub(crate) fn root_binding_of_expr(expr: &HirExpr) -> Option<RootBinding> {
    match &expr.kind {
        HirExprKind::Param(id) => Some(RootBinding::Param(id.0)),
        HirExprKind::Local(id) => Some(RootBinding::Local(id.0)),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => root_binding_of_expr(&f.receiver),
        HirExprKind::Index(i) => root_binding_of_expr(&i.receiver),
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => root_binding_of_expr(inner),
        _ => None,
    }
}
