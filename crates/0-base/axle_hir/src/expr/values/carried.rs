//! The values a literal takes in.

use crate::expr::{AggregateFlow, HirExpr};

impl HirExpr {
    /// The values this expression puts into one new value: the fields of a struct
    /// literal, the payloads of an enum, read through a widening to `T | null`.
    /// `None` for anything else.
    ///
    /// Whoever receives the literal receives each of them. An array literal is out:
    /// who owns its slots is a question of its own.
    pub fn literal_parts(&self) -> Option<Vec<&HirExpr>> {
        match self.peel_object_casts().aggregate_flow() {
            AggregateFlow::Stores(parts) => Some(parts),
            AggregateFlow::Forwards(_) | AggregateFlow::Branching | AggregateFlow::Leaf => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirExpr, HirExprKind, HirFieldInit, HirStructInit};

    const FIRST: LocalId = LocalId::new(3);
    const SECOND: LocalId = LocalId::new(4);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn read(local: LocalId) -> HirExpr {
        expr(HirExprKind::Local(local))
    }

    #[test]
    fn test_literal_parts_of_a_struct_are_its_fields_in_order() {
        let fields =
            [read(FIRST), read(SECOND)]
                .into_iter()
                .enumerate()
                .map(|(position, value)| HirFieldInit {
                    index: FieldIndex::at(position),
                    value,
                    span: Span::dummy(),
                });
        let literal = expr(HirExprKind::StructInit(HirStructInit {
            ty: TypeId::new(1),
            fields: fields.collect(),
            name_span: Span::dummy(),
        }));
        let parts = literal.literal_parts().expect("a struct literal has parts");
        let names: Vec<_> = parts.iter().map(|part| part.reads_local()).collect();
        assert_eq!(names, [Some(FIRST), Some(SECOND)]);
    }

    #[test]
    fn test_literal_parts_of_a_name_are_none() {
        assert!(read(FIRST).literal_parts().is_none());
    }
}
