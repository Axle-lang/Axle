//! Resolve the root `Local` / `Param` binding behind a chain of
//! place projections.
//!
//! Used by ownership-tracking passes (`slot_class`, `ownership::mutate`)
//! to attribute mutations and address-takes to the underlying slot, and by
//! [`ExprWrite::binding`](super::ExprWrite::binding), the one projection from
//! a write to the binding it reaches.
//! The place projections (`as_place`) and the memory indirections
//! `Deref` / `AddrOf` are traversed down to the root binding; any
//! non-place expression or place with no slot root (`Global`,
//! `ScopedPath`, `SelfExpr`, literals, `Call`, …) bottoms out as `None`.

use crate::expr::{HirExpr, HirExprKind, HirLValue, PlaceRef};

/// Root binding of a projection chain — the `Local` / `Param` slot
/// the chain ultimately reads or writes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootBinding {
    Param(u32),
    Local(u32),
}

/// Walk a [`HirLValue`] down to its root [`RootBinding`]. Returns
/// `None` when the chain bottoms out on `Error` or on a value
/// expression that doesn't trace back to a slot.
pub fn root_binding_of_lvalue(lv: &HirLValue) -> Option<RootBinding> {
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

/// Walk a [`HirExpr`] down to its root [`RootBinding`]. Routes through
/// the canonical [`HirExpr::as_place`] projection so a new place
/// variant breaks this match (via `PlaceRef`) instead of being
/// silently classified `None`. `Deref` / `AddrOf` are memory
/// indirections (not `PlaceRef` members), so they are traversed before
/// the place projection. `TupleAccess` descends to its `base`: a tuple
/// element lives in the tuple's slot, so a write through a pointer-like
/// element (`t.0.x = v`) is correctly attributed to `t`'s root binding
/// (without this, E0281 could miss the mutation of a `mut<…>` param
/// reached through a tuple element). `Global` / `ScopedPath` / `SelfExpr`
/// have no `Local` / `Param` slot root and return `None`.
pub fn root_binding_of_expr(expr: &HirExpr) -> Option<RootBinding> {
    if let HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) = &expr.kind {
        return root_binding_of_expr(inner);
    }
    match expr.as_place()? {
        PlaceRef::Param(id) => Some(RootBinding::Param(id.0)),
        PlaceRef::Local(id) => Some(RootBinding::Local(id.0)),
        PlaceRef::Field(f) | PlaceRef::SafeField(f) => root_binding_of_expr(&f.receiver),
        PlaceRef::Index(i) => root_binding_of_expr(&i.receiver),
        PlaceRef::TupleAccess { base, .. } => root_binding_of_expr(base),
        PlaceRef::Global(_) | PlaceRef::ScopedPath { .. } | PlaceRef::SelfExpr => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        AccessBytes, HirFieldExpr, HirIndexExpr, HirLenSource, HirNodeId, HirType, IndexSignedness,
        LoadAbiAttrs, LocalId, ParamId, TypeId,
    };
    use axle_diagnostics::Span;

    use super::*;

    fn node(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn param(id: u32) -> HirExpr {
        node(HirExprKind::Param(ParamId::new(id)), HirType::I32)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)), HirType::I32)
    }

    fn field_of(receiver: HirExpr) -> HirExpr {
        node(
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(receiver),
                index: 0,
                origin: TypeId::new(1),
                load_attrs: LoadAbiAttrs::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
            HirType::I32,
        )
    }

    fn index_of(receiver: HirExpr) -> HirExpr {
        node(
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(local(99)),
                idx_signedness: IndexSignedness::default(),
                check: Default::default(),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
            HirType::I32,
        )
    }

    fn tuple_access_of(base: HirExpr) -> HirExpr {
        node(
            HirExprKind::TupleAccess {
                base: Box::new(base),
                index: 0,
            },
            HirType::I32,
        )
    }

    #[test]
    fn test_root_binding_of_lvalue_local_returns_local() {
        let lv = HirLValue::Local(LocalId::new(3));
        assert_eq!(root_binding_of_lvalue(&lv), Some(RootBinding::Local(3)));
    }

    #[test]
    fn test_root_binding_of_lvalue_field_on_local_returns_local() {
        let lv = HirLValue::Field {
            receiver: Box::new(local(7)),
            index: 0,
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        };
        assert_eq!(root_binding_of_lvalue(&lv), Some(RootBinding::Local(7)));
    }

    #[test]
    fn test_root_binding_of_lvalue_index_on_param_returns_param() {
        let lv = HirLValue::Index {
            receiver: Box::new(param(2)),
            idx: Box::new(local(0)),
            idx_signedness: IndexSignedness::default(),
            check: Default::default(),
            len_source: HirLenSource::Unknown,
            bytes: AccessBytes::default(),
        };
        assert_eq!(root_binding_of_lvalue(&lv), Some(RootBinding::Param(2)));
    }

    #[test]
    fn test_root_binding_of_lvalue_deref_traces_through_inner() {
        let lv = HirLValue::Deref(Box::new(param(5)));
        assert_eq!(root_binding_of_lvalue(&lv), Some(RootBinding::Param(5)));
    }

    #[test]
    fn test_root_binding_of_lvalue_error_returns_none() {
        assert_eq!(root_binding_of_lvalue(&HirLValue::Error), None);
    }

    #[test]
    fn test_root_binding_of_expr_call_receiver_returns_none() {
        // A pure-value expression has no slot root (a non-place
        // `as_place()` returns `None`).
        let lit = node(HirExprKind::IntLiteral(1), HirType::I32);
        assert_eq!(root_binding_of_expr(&lit), None);
    }

    #[test]
    fn test_root_binding_of_expr_addrof_traces_through_inner() {
        let addr = node(HirExprKind::AddrOf(Box::new(local(4))), HirType::I32);
        assert_eq!(root_binding_of_expr(&addr), Some(RootBinding::Local(4)));
    }

    #[test]
    fn test_root_binding_of_expr_tuple_access_traces_to_param_base() {
        // The S2 case: a write through a tuple element (`t.0`) must
        // attribute the mutation to the tuple's root binding, so a
        // `mut<…>` param mutated via `t.0.x = v` is correctly counted.
        let access = tuple_access_of(param(8));
        assert_eq!(root_binding_of_expr(&access), Some(RootBinding::Param(8)));
    }

    #[test]
    fn test_root_binding_of_expr_field_on_tuple_access_traces_to_param() {
        // The exact E0281 shape: `Field { receiver: TupleAccess { base:
        // Param } }` — a field write through a pointer-like tuple
        // element. Without the `TupleAccess` arm this bottomed out at
        // `None` and E0281 fired on a genuinely-mutated param.
        let field = field_of(tuple_access_of(param(6)));
        assert_eq!(root_binding_of_expr(&field), Some(RootBinding::Param(6)));
    }

    #[test]
    fn test_root_binding_of_expr_index_on_tuple_access_traces_to_local() {
        let idx = index_of(tuple_access_of(local(1)));
        assert_eq!(root_binding_of_expr(&idx), Some(RootBinding::Local(1)));
    }

    #[test]
    fn test_root_binding_of_expr_self_returns_none() {
        // `SelfExpr` is a place with no `Local` / `Param` slot root.
        let this = node(HirExprKind::SelfExpr, HirType::I32);
        assert_eq!(root_binding_of_expr(&this), None);
    }
}
