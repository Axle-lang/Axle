//! The object a chain of field reads goes through: `j.a.b` reads out of `j.a`,
//! which reads out of `j`.
//!
//! A launch argument written as such a chain names storage inside `j`, so
//! whoever owns `j` owns what the argument points at. The question is asked in
//! one place so the sema stamp that hands `j` to a task and the codegen that
//! packs `j` for it name the same expression.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (pure classifier).

use crate::expr::{HirExpr, HirExprKind, PlaceStep};

/// A chain of plain field reads that ends at a local.
#[derive(Debug, Clone)]
pub struct FieldChain<'a> {
    /// The local the chain starts from — `j` in `j.a.b`.
    pub root: &'a HirExpr,
    /// Every expression a field is read out of, outermost first, the root last
    /// — `[j.a, j]` for `j.a.b`.
    pub holders: Vec<&'a HirExpr>,
}

impl HirExpr {
    /// The chain of field reads this expression is, when it is nothing else:
    /// at least one `Field`, each reading out of the previous one, down to a
    /// `Local`.
    ///
    /// `None` for anything a field read does not reach a local through — a
    /// call, an index, a safe-navigation read, a cast: those may name storage
    /// the root does not own, so a caller deciding ownership refuses them.
    pub fn field_chain(&self) -> Option<FieldChain<'_>> {
        let mut holders = Vec::new();
        let mut steps = self.place_steps();
        for step in steps.by_ref() {
            match step {
                PlaceStep::Field(field) => holders.push(&*field.receiver),
                PlaceStep::SafeField(_)
                | PlaceStep::Index(_)
                | PlaceStep::TupleElement(_)
                | PlaceStep::Deref(_)
                | PlaceStep::AddrOf(_) => return None,
            }
        }
        let root = steps.reached();
        let ends_at_a_local = matches!(root.kind, HirExprKind::Local(_));
        (ends_at_a_local && !holders.is_empty()).then_some(FieldChain { root, holders })
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::AccessBytes;

    use crate::expr::{HirExpr, HirExprKind, HirFieldExpr};

    const ROOT: LocalId = LocalId::new(3);

    fn wrap(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::new(0, 1), HirType::I32, kind)
    }

    fn local() -> HirExpr {
        wrap(HirExprKind::Local(ROOT))
    }

    fn field_of(receiver: HirExpr) -> HirExpr {
        wrap(HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(receiver),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }))
    }

    #[test]
    fn test_field_chain_of_one_field_names_its_local() {
        let read = field_of(local());
        let chain = read.field_chain().expect("a field of a local is a chain");
        assert!(matches!(chain.root.kind, HirExprKind::Local(id) if id == ROOT));
        assert_eq!(chain.holders.len(), 1);
    }

    #[test]
    fn test_field_chain_of_nested_fields_lists_every_holder_root_last() {
        let read = field_of(field_of(local()));
        let chain = read.field_chain().expect("nested fields are a chain");
        assert_eq!(chain.holders.len(), 2);
        assert!(matches!(chain.holders[0].kind, HirExprKind::Field(_)));
        assert!(matches!(chain.holders[1].kind, HirExprKind::Local(_)));
    }

    #[test]
    fn test_field_chain_refuses_a_bare_local() {
        assert!(local().field_chain().is_none());
    }

    #[test]
    fn test_field_chain_refuses_a_field_of_something_that_is_not_a_local() {
        let read = field_of(wrap(HirExprKind::IntLiteral(7)));
        assert!(read.field_chain().is_none());
    }
}
