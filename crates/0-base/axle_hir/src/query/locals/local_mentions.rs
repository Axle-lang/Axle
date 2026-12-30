//! Which locals a subtree names, read or written.
//!
//! The question an ordering proof asks: "is this binding touched anywhere after
//! that point?". A read and a direct rebind answer it alike, so both are
//! collected; a write *through* a binding (`b[i] = …`, `b.f = …`) reaches the
//! binding as a read of its receiver and is collected that way.
//!
//! Entry: any expression or statement. Exit: the set of local ids, nothing else.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use crate::expr::{HirExpr, HirExprKind};
use crate::stmt::HirStmt;
use crate::visitor::{walk_hir_expr, HirVisit};

/// The locals one walk met as a read or as a direct write target.
struct Mentions {
    locals: HashSet<LocalId>,
}

impl HirVisit for Mentions {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = expr.kind {
            self.locals.insert(id);
        }
        if let Some(id) = expr.written_local() {
            self.locals.insert(id);
        }
        walk_hir_expr(self, expr);
    }
}

impl HirExpr {
    /// Every local this expression reads or rebinds, anywhere inside it.
    pub fn locals_mentioned(&self) -> HashSet<LocalId> {
        let mut walk = Mentions {
            locals: HashSet::new(),
        };
        walk.visit_expr(self);
        walk.locals
    }
}

/// Looks for a local whose value names storage.
#[derive(Default)]
struct StorageReads {
    found: bool,
}

impl HirVisit for StorageReads {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.found |= matches!(expr.kind, HirExprKind::Local(_)) && !expr.ty.is_primitive_or_void();
        walk_hir_expr(self, expr);
    }
}

impl HirExpr {
    /// `true` when some local read inside this expression names storage, so the
    /// value may be, or hold, what a local of the frame already reaches.
    pub fn reads_a_local_naming_storage(&self) -> bool {
        let mut reads = StorageReads::default();
        reads.visit_expr(self);
        reads.found
    }
}

impl HirStmt {
    /// Every local this statement reads or rebinds, anywhere inside it. A
    /// declaration names its own binding only through what its initialiser
    /// reads.
    pub fn locals_mentioned(&self) -> HashSet<LocalId> {
        let mut walk = Mentions {
            locals: HashSet::new(),
        };
        walk.visit_stmt(self);
        walk.locals
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::{ArraySize, HirType};

    use crate::expr::{HirAssignExpr, HirLValue};
    use crate::stmt::HirStmtKind;

    use super::*;

    /// The local a fixture reads.
    const READ: u32 = 1;
    /// The local a fixture rebinds.
    const WRITTEN: u32 = 2;

    fn ex(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    fn rebind(target: u32, value: HirExpr) -> HirExpr {
        ex(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(target)),
            value: Box::new(value),
        }))
    }

    #[test]
    fn test_locals_mentioned_counts_a_rebind_target_and_a_read() {
        let store = rebind(WRITTEN, ex(HirExprKind::Local(LocalId::new(READ))));
        let named = store.locals_mentioned();
        assert!(
            named.contains(&LocalId::new(WRITTEN)),
            "the target is named"
        );
        assert!(named.contains(&LocalId::new(READ)), "the value is named");
    }

    #[test]
    fn test_locals_mentioned_of_a_literal_store_names_only_the_target() {
        let store = rebind(WRITTEN, ex(HirExprKind::IntLiteral(0)));
        let stmt = HirStmt::new(HirStmtKind::Expression(store), Span::dummy());
        assert_eq!(
            stmt.locals_mentioned(),
            HashSet::from([LocalId::new(WRITTEN)])
        );
    }

    #[test]
    fn test_locals_mentioned_of_a_literal_names_nothing() {
        assert!(ex(HirExprKind::IntLiteral(0)).locals_mentioned().is_empty());
    }

    #[test]
    fn test_reads_a_local_naming_storage_finds_an_array_inside_a_store() {
        let array = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(READ)),
        );
        assert!(rebind(WRITTEN, array).reads_a_local_naming_storage());
    }

    #[test]
    fn test_reads_a_local_naming_storage_ignores_a_number() {
        let number = ex(HirExprKind::Local(LocalId::new(READ)));
        assert!(!number.reads_a_local_naming_storage());
        assert!(!ex(HirExprKind::IntLiteral(0)).reads_a_local_naming_storage());
    }

    /// A target is written, not read.
    #[test]
    fn test_reads_a_local_naming_storage_ignores_the_target_of_a_store() {
        assert!(!rebind(WRITTEN, ex(HirExprKind::IntLiteral(0))).reads_a_local_naming_storage());
    }
}
