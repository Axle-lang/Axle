//! A float constant written without a type takes the float width its context
//! asks for.
//!
//! A float literal has no width of its own: `0.5` is whatever the code around
//! it needs. Lowered on its own it defaults to `f64`, and an `f32` slot already
//! retypes a single literal. The same answer is owed wherever a constant meets
//! an `f32`: an operand beside one (`a * 0.5`), a constant expression flowing
//! into one (`let b : f32 = 1.0 / 3.0;`). Without it the constant drags the
//! whole expression to `f64` and every line of `f32` code needs `as f32`.
//!
//! Only a **constant** adopts: a tree whose every leaf is a float literal,
//! joined by negation, the arithmetic operators and `c ? x : y`. A typed value
//! never changes width here, so `a * x` over an `f32` and an `f64` stays the
//! mismatch it is.
//!
//! Entry: a lowered expression and the width offered to it. Exit: the tree
//! retyped in place — every node's type and every operator's unified type — or
//! untouched.

use axle_hir_core::ops::UnaryOp;
use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind};

impl HirExpr {
    /// Retype this float constant to `target`'s float width, when it is one
    /// and `target` is a float type. Answers whether it did.
    pub fn adopt_float_width(&mut self, target: &HirType) -> bool {
        let target = target.peel_nullable();
        if !matches!(target, HirType::F32 | HirType::F64) {
            return false;
        }
        if self.ty == *target || !self.is_float_constant() {
            return false;
        }
        self.retype_float_constant(target);
        true
    }

    /// `true` for a float literal that an `f32` holds exactly: retyping it
    /// changes the width it is read in and not the value. A negative literal is
    /// already one literal when it is lowered.
    pub fn is_exact_in_single_precision(&self) -> bool {
        if let HirExprKind::FloatLiteral(value) = &self.kind {
            return f64::from(*value as f32) == *value;
        }
        false
    }

    /// `true` for a float literal, a negated float constant, an arithmetic
    /// operator over two float constants, or a choice between two of them.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn is_float_constant(&self) -> bool {
        match &self.kind {
            HirExprKind::FloatLiteral(_) => true,
            HirExprKind::Unary(unary) => {
                unary.op == UnaryOp::Neg && unary.operand.is_float_constant()
            }
            HirExprKind::ArithBinary(arith) => {
                arith.lhs.is_float_constant() && arith.rhs.is_float_constant()
            }
            // The condition is a `bool` of its own; only the arms are the value.
            HirExprKind::Ternary(choice) => {
                choice.then_expr.is_float_constant() && choice.else_expr.is_float_constant()
            }
            // Any other node holds a value whose width is its own.
            _ => false,
        }
    }

    /// Give every node of a float constant the type `target`.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn retype_float_constant(&mut self, target: &HirType) {
        self.ty = target.clone();
        match &mut self.kind {
            HirExprKind::Unary(unary) => unary.operand.retype_float_constant(target),
            HirExprKind::ArithBinary(arith) => {
                arith.unified_ty = target.clone();
                arith.lhs.retype_float_constant(target);
                arith.rhs.retype_float_constant(target);
            }
            HirExprKind::Ternary(choice) => {
                choice.then_expr.retype_float_constant(target);
                choice.else_expr.retype_float_constant(target);
            }
            // A literal is a leaf: its type was the whole of it.
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ops::ArithOp;

    use crate::expr::{HirArithBinary, HirUnaryExpr};

    use super::*;

    fn lit(value: f64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F64,
            HirExprKind::FloatLiteral(value),
        )
    }

    fn arith(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F64,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Div,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::F64,
                div: Default::default(),
                signedness: Default::default(),
                exactness: Default::default(),
            }),
        )
    }

    #[test]
    fn test_adopt_float_width_literal_takes_f32() {
        let mut e = lit(0.5);
        assert!(e.adopt_float_width(&HirType::F32));
        assert_eq!(e.ty, HirType::F32);
    }

    #[test]
    fn test_adopt_float_width_constant_expression_retypes_every_node() {
        let negated = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F64,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::Neg,
                operand: Box::new(lit(1.0)),
                exactness: Default::default(),
            }),
        );
        let mut e = arith(negated, lit(3.0));
        assert!(e.adopt_float_width(&HirType::F32));
        let HirExprKind::ArithBinary(a) = &e.kind else {
            panic!("expected the operator");
        };
        assert_eq!(a.unified_ty, HirType::F32);
        assert_eq!(a.lhs.ty, HirType::F32);
        assert_eq!(a.rhs.ty, HirType::F32);
    }

    #[test]
    fn test_adopt_float_width_a_typed_value_keeps_its_width() {
        let value = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::F64,
            HirExprKind::Param(ParamId::new(0)),
        );
        let mut e = arith(lit(1.0), value);
        assert!(!e.adopt_float_width(&HirType::F32));
        assert_eq!(e.ty, HirType::F64);
    }

    #[test]
    fn test_adopt_float_width_a_non_float_target_changes_nothing() {
        let mut e = lit(0.5);
        assert!(!e.adopt_float_width(&HirType::I32));
        assert_eq!(e.ty, HirType::F64);
    }
}
