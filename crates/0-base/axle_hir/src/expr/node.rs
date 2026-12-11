//! `HirExpr` — one typed expression node: its id, span, type and kind.

use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ty::HirType;

use super::HirExprKind;

/// A typed expression node.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirExpr {
    pub id: HirNodeId,
    pub span: Span,
    pub ty: HirType,
    pub kind: HirExprKind,
}

impl HirExpr {
    /// The `ty` of a node is the type of the *value* it yields, so a bounded
    /// slot's type is peeled to its base here: the window belongs to the slot
    /// and is kept by the store, never claimed of a read.
    pub fn new(id: HirNodeId, span: Span, ty: HirType, kind: HirExprKind) -> Self {
        Self {
            id,
            span,
            ty: ty.into_peeled_bounds(),
            kind,
        }
    }

    /// Construct an `Error` placeholder expression — used when sema
    /// has already reported a diagnostic on this node but wants to
    /// keep walking the rest of the tree.
    pub fn error(id: HirNodeId, span: Span, ty: HirType) -> Self {
        Self {
            id,
            span,
            ty: ty.into_peeled_bounds(),
            kind: HirExprKind::Error,
        }
    }

    /// `true` when a diagnostic was already reported for this node, so a check
    /// that reads its type must stay silent instead of cascading a second one.
    ///
    /// A recovery placeholder may advertise `Unit` as its type, and a genuine
    /// `void` call has that same type: the node kind, not the type, tells them
    /// apart, so a `void` value is still refused where a value is required.
    pub fn is_recovery_placeholder(&self) -> bool {
        matches!(self.kind, HirExprKind::Error) || matches!(self.ty, HirType::Error)
    }

    /// Move this node out, leaving an `Error` placeholder that keeps its id and
    /// span, for a rewrite that rebuilds the node around its own content and
    /// writes the result back.
    ///
    /// A placeholder with a fresh or a zero id would be a second node as far as
    /// an id-keyed table is concerned, for as long as it stands.
    pub fn detach(&mut self) -> HirExpr {
        let placeholder = HirExpr::error(self.id, self.span, HirType::Unit);
        std::mem::replace(self, placeholder)
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{BuiltinId, FunctionId, ImportId, LocalId, MethodId, TypeId};

    use super::*;
    use crate::expr::{HirCallTarget, HirLValue};

    #[test]
    fn test_recovery_placeholder_unit_typed_error_node_is_one_and_void_value_is_not() {
        let placeholder = HirExpr::error(HirNodeId::new(1), Span::dummy(), HirType::Unit);
        let typed_error = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::Error,
            HirExprKind::IntLiteral(0),
        );
        let void_value = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::IntLiteral(0),
        );
        assert!(placeholder.is_recovery_placeholder());
        assert!(typed_error.is_recovery_placeholder());
        assert!(!void_value.is_recovery_placeholder());
    }

    #[test]
    fn construct_int_literal() {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        assert!(matches!(e.kind, HirExprKind::IntLiteral(42)));
        assert_eq!(e.ty, HirType::I32);
    }

    #[test]
    fn construct_error_placeholder() {
        let e = HirExpr::error(HirNodeId::new(1), Span::dummy(), HirType::Unit);
        assert!(matches!(e.kind, HirExprKind::Error));
    }

    #[test]
    fn call_target_variants() {
        let _ = HirCallTarget::Function(FunctionId::new(0));
        let _ = HirCallTarget::Method {
            class: TypeId::new(1),
            method: MethodId::new(2),
        };
        let _ = HirCallTarget::Builtin(BuiltinId::new(3));
        let _ = HirCallTarget::Constructor(TypeId::new(4));
        let _ = HirCallTarget::Indirect(Box::new(HirExpr::error(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
        )));
        let _ = HirCallTarget::Import(ImportId::new(6));
    }

    #[test]
    fn lvalue_local_roundtrip() {
        let lv = HirLValue::Local(LocalId::new(3));
        if let HirLValue::Local(id) = lv {
            assert_eq!(id, LocalId::new(3));
        } else {
            panic!("expected Local");
        }
    }

    const DETACHED_ID: u32 = 5;
    const DETACHED_VALUE: i128 = 7;

    /// The rewrite that calls `detach` rebuilds the node around the content it
    /// took. The placeholder left behind keeps the id, because an id-keyed table
    /// would otherwise see a second node where there is one.
    #[test]
    fn test_detach_takes_the_content_and_leaves_an_error_under_the_same_id() {
        let mut expr = HirExpr::new(
            HirNodeId::new(DETACHED_ID),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(DETACHED_VALUE),
        );
        let original_span = expr.span;
        let taken = expr.detach();
        assert!(matches!(
            taken.kind,
            HirExprKind::IntLiteral(DETACHED_VALUE)
        ));
        assert_eq!(taken.ty, HirType::I32);
        assert_eq!(taken.id, HirNodeId::new(DETACHED_ID));
        assert_eq!(taken.span, original_span);
        assert!(matches!(expr.kind, HirExprKind::Error));
        assert_eq!(expr.id, HirNodeId::new(DETACHED_ID));
        assert_eq!(expr.span, original_span);
        assert_eq!(expr.ty, HirType::Unit);
    }
}
