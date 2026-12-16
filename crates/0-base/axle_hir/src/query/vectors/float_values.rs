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
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use crate::expr::{HirArithBinary, HirExpr, HirExprKind};
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind};

    fn local_of(ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty,
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn block_of(value: HirExpr) -> HirBlock {
        let statement = HirStmt::new(HirStmtKind::Expression(value), Span::dummy());
        HirBlock::new(vec![statement], Span::dummy())
    }

    fn block_reading(ty: HirType) -> HirBlock {
        block_of(local_of(ty))
    }

    /// `lhs + rhs` typed as an integer, the shape whose float sits below the
    /// root.
    fn integer_sum_of(lhs: HirType, rhs: HirType) -> HirBlock {
        block_of(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Add,
                lhs: Box::new(local_of(lhs)),
                rhs: Box::new(local_of(rhs)),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
                exactness: Default::default(),
            }),
        ))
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

    /// A float below the root of a statement still makes the body a float
    /// body: the walk descends through the operands.
    #[test]
    fn test_holds_float_value_sees_a_float_operand_under_an_integer_root() {
        assert!(integer_sum_of(HirType::F64, HirType::I32).holds_float_value());
        assert!(integer_sum_of(HirType::I32, HirType::F32).holds_float_value());
    }

    #[test]
    fn test_holds_float_value_refuses_integer_operands_under_an_integer_root() {
        assert!(!integer_sum_of(HirType::I32, HirType::I32).holds_float_value());
    }

    #[test]
    fn test_holds_float_value_refuses_an_empty_body() {
        assert!(!HirBlock::new(Vec::new(), Span::dummy()).holds_float_value());
    }
}
