//! Which stores place a value where it can outlive the frame that made it.
//!
//! [`EscapeKind::of_store`] is read by the borrow-escape check
//! (`hir_checks::ownership::borrow_escape`, E0513). The other escape positions, a
//! retained call argument and a `spawn` capture, are decided by the walkers that
//! own the ownership facts (`escape::collector`, `escape::arena::frame_escape`)
//! and by the E0509 spawn-capture check.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier,
//! no mutation, no diagnostics).

use axle_hir::expr::HirLValue;

/// The kind of escape a **store** position represents — exactly the range of
/// [`EscapeKind::of_store`], which is the only thing that produces one. The store
/// kinds mirror the `HirLValue` store targets; `InFrame` is the non-escape (a
/// bare local rebind stays scoped).
///
/// A retained call argument and a `spawn` capture are escapes too, and they
/// are classified where they are *decided* — by the two escape walkers'
/// argument arms and by the upstream E0509 spawn-capture check. Naming them
/// here as variants nothing constructs would claim this enum is the whole
/// position set when it is the store half of it, and an unconstructible
/// variant is a claim no consumer can be held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeKind {
    /// Stored into a struct field (`obj.f = v`).
    StoredField,
    /// Stored into an array element (`arr[i] = v`).
    StoredIndex,
    /// Stored through a pointer (`*p = v`).
    StoredDeref,
    /// Stored over the value a `mut` parameter is, which is the caller's (`p = v`).
    StoredInCaller,
    /// Stays within the current frame — not an escape.
    InFrame,
}

impl EscapeKind {
    /// The escape a store into `target` is. A bare `Local` rebind (or an `Error`
    /// placeholder) stays inside the frame; every other store writes a location
    /// that outlives the call.
    pub fn of_store(target: &HirLValue) -> Self {
        match target {
            HirLValue::Field { .. } => EscapeKind::StoredField,
            HirLValue::Index { .. } => EscapeKind::StoredIndex,
            HirLValue::Deref(_) => EscapeKind::StoredDeref,
            HirLValue::Param(_) => EscapeKind::StoredInCaller,
            HirLValue::Local(_) | HirLValue::Error => EscapeKind::InFrame,
        }
    }

    /// The human phrasing this escape carries in a diagnostic, or `None` for a
    /// position that does not itself outlive the call (`InFrame`). The store
    /// strings are the ones E0513 renders.
    pub fn diagnostic_via(self) -> Option<&'static str> {
        match self {
            EscapeKind::StoredField => Some("stored in a field"),
            EscapeKind::StoredIndex => Some("stored in an array element"),
            EscapeKind::StoredDeref => Some("stored through a pointer"),
            EscapeKind::StoredInCaller => Some("stored in the caller's value"),
            EscapeKind::InFrame => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// A store into a field / index / pointer classifies as an escape and
    /// carries the E0513 phrasing; a bare local rebind stays in-frame.
    #[test]
    fn test_of_store_deref_store_is_stored_deref() {
        let target = HirLValue::Deref(Box::new(local(1)));
        assert_eq!(EscapeKind::of_store(&target), EscapeKind::StoredDeref);
        assert_eq!(
            EscapeKind::of_store(&target).diagnostic_via(),
            Some("stored through a pointer")
        );
    }

    #[test]
    fn test_of_store_local_store_is_in_frame() {
        let target = HirLValue::Local(LocalId::new(1));
        assert_eq!(EscapeKind::of_store(&target), EscapeKind::InFrame);
        assert_eq!(EscapeKind::of_store(&target).diagnostic_via(), None);
    }
}
