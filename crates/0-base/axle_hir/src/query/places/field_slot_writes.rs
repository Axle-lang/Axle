//! The field slots a body stores into or hands the address of — the whole-body
//! form of [`HirExpr::field_write`], so a consumer asking "which fields can this
//! code rewrite?" reads one answer instead of re-declaring a visitor that spells
//! the store and address shapes its own way.
//!
//! Entry: any [`HirBlock`]. Exit: every [`FieldSlot`] a node of the subtree
//! writes, split by how: stored directly, or addressed.

use std::collections::HashSet;

use axle_hir_core::verdict::FieldSlot;

use crate::expr::{ExprWrite, HirExpr};
use crate::stmt::HirBlock;
use crate::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

/// The field slots a block writes.
#[derive(Debug, Default)]
pub struct FieldSlotWrites {
    /// Slots filled by `=`, `op=` or `++` / `--`.
    pub stored: HashSet<FieldSlot>,
    /// Slots whose address is taken (`&obj.f`): an aliased pointer can store
    /// through the field later, out of sight of a scan for direct stores.
    pub addressed: HashSet<FieldSlot>,
}

impl HirBlock {
    /// The field slots written anywhere in this block, nested expressions
    /// included.
    pub fn field_slot_writes(&self) -> FieldSlotWrites {
        let mut writes = FieldSlotWrites::default();
        walk_hir_block(&mut writes, self);
        writes
    }
}

impl FieldSlotWrites {
    /// Every written slot, stored or addressed.
    pub fn all(&self) -> impl Iterator<Item = FieldSlot> + '_ {
        self.stored.iter().chain(&self.addressed).copied()
    }
}

impl HirVisit for FieldSlotWrites {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(write) = expr.field_write() {
            match expr.kind.write() {
                Some(ExprWrite::AddrOf(_)) => self.addressed.insert(write.slot()),
                Some(ExprWrite::Place(_)) | None => self.stored.insert(write.slot()),
            };
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{HirAssignExpr, HirExprKind, HirFieldExpr, HirLValue};
    use crate::stmt::{HirStmt, HirStmtKind};

    const CLASS: TypeId = TypeId::new(2);
    const STORED_FIELD: FieldIndex = FieldIndex::new(1);
    const ADDRESSED_FIELD: FieldIndex = FieldIndex::new(3);

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn receiver() -> Box<HirExpr> {
        Box::new(expr(HirExprKind::Local(LocalId::new(4))))
    }

    fn store(index: FieldIndex) -> HirExpr {
        expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Field {
                receiver: receiver(),
                index,
                origin: CLASS,
                bytes: Default::default(),
            },
            value: Box::new(expr(HirExprKind::IntLiteral(0))),
        }))
    }

    fn address_of_field(index: FieldIndex) -> HirExpr {
        let field = expr(HirExprKind::Field(HirFieldExpr::new(
            receiver(),
            index,
            CLASS,
        )));
        expr(HirExprKind::AddrOf(Box::new(field)))
    }

    fn block_of(exprs: Vec<HirExpr>) -> HirBlock {
        let stmts = exprs
            .into_iter()
            .map(|e| HirStmt::new(HirStmtKind::Expression(e), Span::dummy()))
            .collect();
        HirBlock {
            stmts,
            result: None,
            span: Span::dummy(),
        }
    }

    #[test]
    fn test_field_slot_writes_splits_a_store_from_an_address_taken() {
        let block = block_of(vec![store(STORED_FIELD), address_of_field(ADDRESSED_FIELD)]);
        let writes = block.field_slot_writes();
        let stored = FieldSlot {
            origin: CLASS,
            index: STORED_FIELD,
        };
        let addressed = FieldSlot {
            origin: CLASS,
            index: ADDRESSED_FIELD,
        };
        assert_eq!(writes.stored, HashSet::from([stored]));
        assert_eq!(writes.addressed, HashSet::from([addressed]));
        assert_eq!(writes.all().collect::<HashSet<_>>().len(), 2);
    }

    #[test]
    fn test_field_slot_writes_ignores_a_local_store_and_a_plain_read() {
        let to_local = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(4)),
            value: Box::new(expr(HirExprKind::IntLiteral(0))),
        }));
        let read = expr(HirExprKind::Field(HirFieldExpr::new(
            receiver(),
            STORED_FIELD,
            CLASS,
        )));
        let writes = block_of(vec![to_local, read]).field_slot_writes();
        assert_eq!(writes.all().count(), 0);
    }
}
