//! The user type an expression *names*, as opposed to the type it evaluates to.
//!
//! A consumer that renames a type, jumps to its declaration or counts its uses
//! needs every expression that spells it: a struct literal, an allocation, a
//! scoped path, a cast or type-check target, a constructor call. One answer
//! here keeps those consumers from disagreeing about which forms count.
//!
//! Entry: any expression. Exit: the declared type's id, or `None` for every form
//! that names no user type (a builtin or lambda call, a literal, an operator).

use crate::{HirCallTarget, HirExpr, HirExprKind, HirType, TypeId};

impl HirType {
    /// The class id under pointer, nullable and arena wrappers, looking through
    /// a `Future` or `Range` as well: `Future<Node>` and `Range<Node>` name
    /// `Node`. [`Self::peel_class_id`] stops at both, because neither is itself
    /// a class shape.
    #[allow(clippy::wildcard_enum_match_arm)] // every non-wrapper shape is `peel_class_id`'s to answer
    pub fn peel_class_id_through_future(&self) -> Option<TypeId> {
        match self {
            HirType::Future(inner) | HirType::Range(inner) => inner.peel_class_id_through_future(),
            other => other.peel_class_id(),
        }
    }
}

impl HirExpr {
    /// The user type this expression names: the type of a struct literal, of an
    /// allocation (`new`, stack, shared or arena), the namespace of a scoped
    /// path, the target of a cast or a type-check, or the class a constructor
    /// call builds.
    ///
    /// A form outside that list answers `None`, the direction that makes a
    /// consumer skip an expression rather than attribute it to the wrong type.
    #[allow(clippy::wildcard_enum_match_arm)] // an unlisted form names no type: `None` is the safe answer
    pub fn named_type_id(&self) -> Option<TypeId> {
        match &self.kind {
            HirExprKind::StructInit(init) => Some(init.ty),
            HirExprKind::StackAlloc(alloc)
            | HirExprKind::HeapAlloc(alloc)
            | HirExprKind::SharedAlloc(alloc) => Some(alloc.ty),
            HirExprKind::ArenaAlloc(alloc) => Some(alloc.ty),
            HirExprKind::ScopedPath { namespace, .. } => Some(*namespace),
            HirExprKind::TypeCheck(check) => Some(check.against),
            HirExprKind::Cast(cast) => cast.to.peel_class_id_through_future(),
            HirExprKind::Call(call) => match &call.target {
                HirCallTarget::Constructor(class) => Some(*class),
                _ => None,
            },
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::{CallEffect, HirCallExpr, HirNodeId, HirStructInit, HirTypeCheck};

    const CLASS: u32 = 7;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::new(0, 1), HirType::Unit, kind)
    }

    fn class() -> TypeId {
        TypeId::new(CLASS)
    }

    #[test]
    fn test_named_type_id_struct_init_names_its_type() {
        let init = HirStructInit {
            ty: class(),
            fields: Vec::new(),
            name_span: Span::new(0, 1),
        };
        assert_eq!(
            expr(HirExprKind::StructInit(init)).named_type_id(),
            Some(class())
        );
    }

    #[test]
    fn test_named_type_id_scoped_path_names_its_namespace() {
        let path = HirExprKind::ScopedPath {
            namespace: class(),
            name: "make".into(),
        };
        assert_eq!(expr(path).named_type_id(), Some(class()));
    }

    #[test]
    fn test_named_type_id_type_check_names_its_target() {
        let check = HirTypeCheck {
            expr: Box::new(expr(HirExprKind::IntLiteral(0))),
            against: class(),
        };
        assert_eq!(
            expr(HirExprKind::TypeCheck(check)).named_type_id(),
            Some(class())
        );
    }

    #[test]
    fn test_named_type_id_constructor_call_names_its_class() {
        let call = HirCallExpr {
            target: HirCallTarget::Constructor(class()),
            args: Vec::new(),
            callee_span: Span::new(0, 1),
            effect: CallEffect::default(),
        };
        assert_eq!(expr(HirExprKind::Call(call)).named_type_id(), Some(class()));
    }

    #[test]
    fn test_named_type_id_literal_names_nothing() {
        assert_eq!(expr(HirExprKind::IntLiteral(3)).named_type_id(), None);
    }

    #[test]
    fn test_peel_class_id_through_future_reads_into_future_and_range() {
        let future = HirType::Future(Box::new(HirType::User(class())));
        let owned = HirType::HeapOwned(Box::new(HirType::User(class())));
        let range = HirType::Range(Box::new(owned));
        assert_eq!(future.peel_class_id_through_future(), Some(class()));
        assert_eq!(range.peel_class_id_through_future(), Some(class()));
        assert_eq!(future.peel_class_id(), None);
    }

    #[test]
    fn test_peel_class_id_through_future_declines_a_primitive() {
        assert_eq!(HirType::I32.peel_class_id_through_future(), None);
    }
}
