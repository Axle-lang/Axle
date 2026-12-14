//! Which lanes a statement's vector values compute on.
//!
//! A rewrite into vectors answers the same question about every value it
//! builds; the classifier walks them all, so a float lane anywhere in the
//! statement is seen whatever expression holds it.

use axle_hir_core::vector::VectorShape;

use crate::expr::HirExpr;
use crate::stmt::HirStmt;
use crate::visitor::{walk_hir_expr, HirVisit};

impl HirStmt {
    /// Whether some vector value in `self` has float lanes.
    pub fn holds_float_vector(&self) -> bool {
        let mut lanes = FloatLanes { found: false };
        lanes.visit_stmt(self);
        lanes.found
    }
}

struct FloatLanes {
    found: bool,
}

impl HirVisit for FloatLanes {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        self.found = VectorShape::from_vec_type(&expr.ty).is_some_and(|s| s.elem.is_float());
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use crate::expr::{HirExpr, HirExprKind};
    use crate::stmt::{HirStmt, HirStmtKind};
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::vector::{VectorElem, VectorShape};

    /// The number of lanes of the fixtures' vectors.
    const LANES: u32 = 4;

    fn statement_over(elem: VectorElem) -> HirStmt {
        let value = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            VectorShape::new(elem, LANES).vec(),
            HirExprKind::Local(LocalId::new(0)),
        );
        HirStmt::new(HirStmtKind::Expression(value), Span::dummy())
    }

    #[test]
    fn test_holds_float_vector_sees_a_float_lane() {
        assert!(statement_over(VectorElem::F32).holds_float_vector());
        assert!(statement_over(VectorElem::F64).holds_float_vector());
    }

    #[test]
    fn test_holds_float_vector_refuses_integer_lanes() {
        assert!(!statement_over(VectorElem::I32).holds_float_vector());
        assert!(!statement_over(VectorElem::U8).holds_float_vector());
    }
}
