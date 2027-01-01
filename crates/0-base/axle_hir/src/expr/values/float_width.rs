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
//! A constant the program converts itself (`2.0 as f32`) keeps its conversion
//! while widths are adopted: [`HirExpr::literal_converted_to_float`] answers
//! what it converts to, for the pass that folds it once the widths are settled.
//!
//! Entry: a lowered expression and the width offered to it. Exit: the tree
//! retyped in place — every node's type and every operator's unified type — or
//! untouched.

use axle_hir_core::ops::UnaryOp;
use axle_hir_core::ty::HirType;

use crate::expr::{HirExpr, HirExprKind};

/// The widest magnitude an `f32` holds as an integer without rounding: 2^24.
const F32_EXACT_INTEGER_LIMIT: i128 = 1 << 24;

/// The widest magnitude an `f64` holds as an integer without rounding: 2^53.
const F64_EXACT_INTEGER_LIMIT: i128 = 1 << 53;

impl HirExpr {
    /// The value this literal has once converted to the float type `to`, when
    /// it is a float literal or an integer literal the float holds exactly.
    ///
    /// `2.0 as f32` is the constant `2.0` at the width `f32`, so it can be
    /// written as that constant: every pass that reads a constant then sees
    /// one, where a conversion node over a literal reads as an operation.
    pub fn literal_converted_to_float(&self, to: &HirType) -> Option<f64> {
        if !matches!(to, HirType::F32 | HirType::F64) {
            return None;
        }
        let single = *to == HirType::F32;
        if let HirExprKind::FloatLiteral(value) = &self.kind {
            // An `f32` literal keeps its unrounded decimal in the `f64` payload.
            let source = match self.ty == HirType::F32 {
                true => f64::from(*value as f32),
                false => *value,
            };
            return match single {
                true => Some(f64::from(source as f32)),
                false => Some(source),
            };
        }
        if let HirExprKind::IntLiteral(value) = &self.kind {
            let limit = match single {
                true => F32_EXACT_INTEGER_LIMIT,
                false => F64_EXACT_INTEGER_LIMIT,
            };
            return (-limit..=limit).contains(value).then_some(*value as f64);
        }
        None
    }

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

    fn int(value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    #[test]
    fn test_literal_converted_to_float_holds_the_exact_integer_range_and_no_more() {
        for (value, to, folds) in [
            (F32_EXACT_INTEGER_LIMIT, HirType::F32, true),
            (F32_EXACT_INTEGER_LIMIT + 1, HirType::F32, false),
            (-F32_EXACT_INTEGER_LIMIT, HirType::F32, true),
            (F64_EXACT_INTEGER_LIMIT, HirType::F64, true),
            (F64_EXACT_INTEGER_LIMIT + 1, HirType::F64, false),
        ] {
            assert_eq!(
                int(value).literal_converted_to_float(&to).is_some(),
                folds,
                "{value} as {to:?}"
            );
        }
    }

    #[test]
    fn test_literal_converted_to_float_refuses_the_extreme_integers() {
        for value in [i128::MIN, i128::MAX] {
            for to in [HirType::F32, HirType::F64] {
                assert!(
                    int(value).literal_converted_to_float(&to).is_none(),
                    "{value} as {to:?}"
                );
            }
        }
    }

    #[test]
    fn test_literal_converted_to_float_answers_nothing_for_a_non_float_or_nullable_target() {
        let nullable = HirType::Nullable(Box::new(HirType::F32));

        assert!(int(3).literal_converted_to_float(&HirType::I64).is_none());
        assert!(int(3).literal_converted_to_float(&nullable).is_none());
        assert!(lit(0.5).literal_converted_to_float(&nullable).is_none());
    }

    #[test]
    fn test_literal_converted_to_float_rounds_to_single_precision() {
        assert_eq!(
            lit(0.1).literal_converted_to_float(&HirType::F32),
            Some(f64::from(0.1_f32))
        );
        assert_eq!(
            lit(0.1).literal_converted_to_float(&HirType::F64),
            Some(0.1)
        );
    }

    #[test]
    fn test_literal_converted_to_float_reads_an_f32_literal_at_its_rounded_value() {
        let mut single = lit(0.1);
        assert!(single.adopt_float_width(&HirType::F32));
        assert_eq!(
            single.literal_converted_to_float(&HirType::F64),
            Some(f64::from(0.1_f32))
        );
        assert_ne!(single.literal_converted_to_float(&HirType::F64), Some(0.1));
    }

    #[test]
    fn test_adopt_float_width_a_non_float_target_changes_nothing() {
        let mut e = lit(0.5);
        assert!(!e.adopt_float_width(&HirType::I32));
        assert_eq!(e.ty, HirType::F64);
    }
}

#[cfg(test)]
#[path = "float_width_tests.rs"]
mod float_width_tests;
