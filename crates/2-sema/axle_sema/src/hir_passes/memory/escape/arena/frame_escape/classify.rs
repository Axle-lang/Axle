//! One-shot predicates the frame-escape walk asks about a single expression or
//! type, with no walker state.

use axle_hir::{HirExpr, HirExprKind, HirType, LocalId};

/// `true` for a `HeapOwned<class>` object value — a single owned heap
/// instance whose container field releases it with `libc::free`.
/// Excludes `HeapOwned<primitive>` array buffers (no class id) and
/// `HeapShared` / arena / borrow wrappers.
pub(super) fn is_heap_owned_object(ty: &HirType) -> bool {
    matches!(ty, HirType::HeapOwned(inner) if inner.peel_class_id().is_some())
}

/// The bare source local of an alias reassignment (`q = p` / `q = p as T`),
/// peeling `Cast` / `AddrOf`. `None` for any RHS that is not a local read.
pub(super) fn alias_source_local(rhs: &HirExpr) -> Option<LocalId> {
    match &rhs.kind {
        HirExprKind::Local(id) => Some(*id),
        HirExprKind::Cast(c) => alias_source_local(&c.expr),
        HirExprKind::AddrOf(inner) => alias_source_local(inner),
        _ => None,
    }
}
