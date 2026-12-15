//! Whether a body computes on a float at all: the question asked before the
//! vectoriser is run on scratch copies to learn which loops gain float lanes.
//!
//! A loop rewritten onto float lanes reads or writes a float scalar, whatever
//! holds it (a local, a parameter, a field, an element), and an expression of
//! that scalar type is in the body. A body with none is spared the probe.

use crate::expr::HirExpr;
use crate::stmt::HirBlock;
use crate::visitor::{walk_hir_expr, HirVisit};

impl HirBlock {
    /// Whether some expression of `self`, at any depth, is an `f32` or an `f64`.
    pub fn holds_float_value(&self) -> bool {
        let mut finder = FloatFinder { found: false };
        finder.visit_block(self);
        finder.found
    }
}

struct FloatFinder {
    found: bool,
}

impl HirVisit for FloatFinder {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        self.found = expr.ty.is_float();
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use crate::expr::{HirExpr, HirExprKind};
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

    fn block_reading(ty: HirType) -> HirBlock {
        let value = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Local(LocalId::new(0)),
        );
        let statement = HirStmt::new(HirStmtKind::Expression(value), Span::dummy());
        HirBlock::new(vec![statement], Span::dummy())
    }

    #[test]
    fn test_holds_float_value_sees_both_widths() {
        assert!(block_reading(HirType::F32).holds_float_value());
        assert!(block_reading(HirType::F64).holds_float_value());
    }

    #[test]
    fn test_holds_float_value_refuses_a_body_of_integers() {
        assert!(!block_reading(HirType::I32).holds_float_value());
        assert!(!block_reading(HirType::U8).holds_float_value());
    }
}
