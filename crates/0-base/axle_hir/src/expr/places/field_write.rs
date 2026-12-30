//! The object field a node writes — the question "who stores into this class's
//! field?" asked once, over [`HirExprKind::write`], so a pass counting the writers
//! of a field cannot miss a spelling of one.
//!
//! Entry: any [`HirExpr`]. Exit: [`Some`] iff the node itself stores into a field
//! of an object, or hands out the address of one. A caller still descends into
//! subexpressions to reach nested writes.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::FieldSlot;

use crate::expr::{ExprWrite, HirExpr, HirLValue, MutationRef};

/// One write to a field of an object, as the node spells it.
#[derive(Debug, Clone, Copy)]
pub struct FieldWrite<'a> {
    /// The object written through, with its enclosing casts removed: a store
    /// through `(p as T).f` writes `p`'s field.
    pub receiver: &'a HirExpr,
    /// The field's flattened index.
    pub index: FieldIndex,
    /// The class that declares the field.
    pub origin: TypeId,
    /// The value a plain assignment places in the field. `None` when the slot's
    /// new content is not an operand — a compound update, a `++`, or an address
    /// taken, after which anything may be written through it.
    pub stored: Option<&'a HirExpr>,
}

impl FieldWrite<'_> {
    /// The storage this write fills.
    pub fn slot(&self) -> FieldSlot {
        FieldSlot {
            origin: self.origin,
            index: self.index,
        }
    }
}

impl HirExpr {
    /// The field this node writes, or `None` when it writes no object field.
    ///
    /// An address taken of a field counts, because nothing bounds what is written
    /// through it afterwards: a caller counting writers must see it as one.
    pub fn field_write(&self) -> Option<FieldWrite<'_>> {
        match self.kind.write()? {
            ExprWrite::Place(HirLValue::Field {
                receiver,
                index,
                origin,
                ..
            }) => Some(FieldWrite {
                receiver: receiver.peel_casts(),
                index: *index,
                origin: *origin,
                stored: match self.as_mutation() {
                    Some(MutationRef::Assign(assign)) => Some(&*assign.value),
                    Some(MutationRef::Compound(_) | MutationRef::IncDec(_)) | None => None,
                },
            }),
            ExprWrite::AddrOf(operand) => {
                let field = operand.whole_field_read()?;
                Some(FieldWrite {
                    receiver: field.receiver.peel_casts(),
                    index: field.index,
                    origin: field.origin,
                    stored: None,
                })
            }
            ExprWrite::Place(
                HirLValue::Local(_)
                | HirLValue::Param(_)
                | HirLValue::Index { .. }
                | HirLValue::Deref(_)
                | HirLValue::Error,
            ) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{HirAssignExpr, HirExprKind, HirFieldExpr};

    const CLASS: TypeId = TypeId::new(2);
    const FIELD: FieldIndex = FieldIndex::new(1);
    const CONTAINER: LocalId = LocalId::new(4);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn container() -> HirExpr {
        expr(HirExprKind::Local(CONTAINER))
    }

    fn store_to_field() -> HirExpr {
        expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Field {
                receiver: Box::new(container()),
                index: FIELD,
                origin: CLASS,
                bytes: Default::default(),
            },
            value: Box::new(expr(HirExprKind::IntLiteral(7))),
        }))
    }

    #[test]
    fn test_field_write_reads_an_assignment_to_a_field() {
        let node = store_to_field();
        let write = node.field_write().expect("a field store is a field write");
        assert_eq!(write.index, FIELD);
        assert_eq!(write.origin, CLASS);
        assert!(write.receiver.is_local(CONTAINER));
        assert!(write.stored.is_some());
    }

    #[test]
    fn test_field_write_reads_an_address_taken_of_a_field_with_no_stored_value() {
        let field = expr(HirExprKind::Field(HirFieldExpr::new(
            Box::new(container()),
            FIELD,
            CLASS,
        )));
        let node = expr(HirExprKind::AddrOf(Box::new(field)));
        let write = node
            .field_write()
            .expect("an address of a field is a write");
        assert_eq!(write.index, FIELD);
        assert!(write.stored.is_none());
    }

    #[test]
    fn test_field_write_declines_a_store_to_a_local() {
        let node = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(CONTAINER),
            value: Box::new(expr(HirExprKind::IntLiteral(7))),
        }));
        assert!(node.field_write().is_none());
    }

    #[test]
    fn test_field_write_declines_a_read() {
        assert!(container().field_write().is_none());
    }
}
