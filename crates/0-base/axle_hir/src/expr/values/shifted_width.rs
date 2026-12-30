//! A literal shifted by a variable takes the integer width its context asks for.
//!
//! `1 << n` has no width of its own: the `1` is whatever the code around it
//! needs, and lowered alone it defaults to `i32`. The count is confined to the
//! width of what it shifts, so widening the **result** comes too late: `1 << 40`
//! would already have become `1 << 8`. The width has to reach the literal.
//!
//! Only a **constant** adopts: a tree whose every value is an integer literal,
//! under arithmetic, bitwise and shift operators and `c ? x : y`. The count is not
//! one of those values, but one written as a literal must lie below the new width:
//! `c ? 1 << 20 : 1` is no `u8`. A constant with no shift in it is left
//! alone: its value is known, so a cast converts it without loss.
//!
//! Entry: a lowered expression and the type offered to it. Exit: the tree retyped
//! in place, with each count confined to the new width, or untouched.

use axle_common::IntKind;
use axle_hir_core::ops::{BitOp, UnaryOp};
use axle_hir_core::ty::HirType;

use crate::expr::{HirBitBinary, HirExpr, HirExprKind};

impl HirExpr {
    /// Retype this constant to the integer type `target`, when a shift in it makes
    /// its value depend on the width and `target` has room for each of its literals.
    /// Answers whether it did.
    pub fn adopt_shifted_width(&mut self, target: &HirType) -> bool {
        let target = target.peel_nullable();
        let Some(kind) = target.int_kind() else {
            return false;
        };
        if self.ty == *target || !self.holds_a_shift() || !self.is_constant_within(kind) {
            return false;
        }
        self.retype_integer_constant(target, kind);
        true
    }

    /// Whether every value this expression computes from is a literal `kind` holds, and
    /// every shift in it is one `kind` can make.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn is_constant_within(&self, kind: IntKind) -> bool {
        match &self.kind {
            HirExprKind::IntLiteral(value) => kind.contains(*value),
            HirExprKind::Unary(unary) => {
                let exists_on_kind = match unary.op {
                    UnaryOp::Neg => kind.is_signed(),
                    UnaryOp::BitNot => true,
                    UnaryOp::LogicalNot => false,
                };
                exists_on_kind && unary.operand.is_constant_within(kind)
            }
            HirExprKind::ArithBinary(arith) => {
                arith.lhs.is_constant_within(kind) && arith.rhs.is_constant_within(kind)
            }
            HirExprKind::BitBinary(bit) => {
                let right_side_fits = match bit.op.is_shift() {
                    true => bit.count_can_be_confined_to(kind.bits()),
                    false => bit.rhs.is_constant_within(kind),
                };
                right_side_fits && bit.lhs.is_constant_within(kind)
            }
            // The condition is a `bool` of its own; only the arms are the value.
            HirExprKind::Ternary(choice) => {
                choice.then_expr.is_constant_within(kind)
                    && choice.else_expr.is_constant_within(kind)
            }
            // Any other node holds a value whose width is its own.
            _ => false,
        }
    }

    /// Whether a shift is among the operators of this constant.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn holds_a_shift(&self) -> bool {
        match &self.kind {
            HirExprKind::Unary(unary) => unary.operand.holds_a_shift(),
            HirExprKind::ArithBinary(arith) => {
                arith.lhs.holds_a_shift() || arith.rhs.holds_a_shift()
            }
            HirExprKind::BitBinary(bit) => {
                bit.op.is_shift() || bit.lhs.holds_a_shift() || bit.rhs.holds_a_shift()
            }
            HirExprKind::Ternary(choice) => {
                choice.then_expr.holds_a_shift() || choice.else_expr.holds_a_shift()
            }
            // A leaf, or a node whose own operators are not of this constant.
            _ => false,
        }
    }

    /// Give every value of a constant the type `target`, whose kind is `kind`.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn retype_integer_constant(&mut self, target: &HirType, kind: IntKind) {
        self.ty = target.clone();
        match &mut self.kind {
            HirExprKind::Unary(unary) => unary.operand.retype_integer_constant(target, kind),
            HirExprKind::ArithBinary(arith) => {
                arith.unified_ty = target.clone();
                arith.lhs.retype_integer_constant(target, kind);
                arith.rhs.retype_integer_constant(target, kind);
            }
            HirExprKind::BitBinary(bit) => {
                bit.lhs.retype_integer_constant(target, kind);
                match bit.op.is_shift() {
                    true => bit.confine_count_to(kind.bits()),
                    false => bit.rhs.retype_integer_constant(target, kind),
                }
            }
            HirExprKind::Ternary(choice) => {
                choice.then_expr.retype_integer_constant(target, kind);
                choice.else_expr.retype_integer_constant(target, kind);
            }
            // A literal is a leaf: its type was the whole of it.
            _ => {}
        }
    }
}

impl HirBitBinary {
    /// Whether the count of this shift is right for a value `width` bits wide. A count
    /// known only at run time is masked to any width; a literal is taken as written.
    fn count_can_be_confined_to(&self, width: u32) -> bool {
        match self.rhs.as_int_literal() {
            Some(count) => (0..i128::from(width)).contains(&count),
            None => true,
        }
    }

    /// Confine the count of this shift to `[0, width)`, given that lowering has
    /// confined it to the former width. That leaves two shapes: a literal, which
    /// needs no mask, and `count & (former width - 1)`.
    fn confine_count_to(&mut self, width: u32) {
        let HirExprKind::BitBinary(confined) = &mut self.rhs.kind else {
            return;
        };
        if confined.op != BitOp::And {
            return;
        }
        if let HirExprKind::IntLiteral(mask) = &mut confined.rhs.kind {
            *mask = i128::from(width - 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ops::ArithOp;

    use super::*;
    use crate::expr::{HirArithBinary, HirConditional, HirUnaryExpr};

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn literal(value: i128) -> HirExpr {
        node(HirType::I32, HirExprKind::IntLiteral(value))
    }

    fn variable() -> HirExpr {
        node(HirType::I32, HirExprKind::Param(ParamId::new(0)))
    }

    fn bit(op: BitOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::BitBinary(HirBitBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                signedness: Default::default(),
            }),
        )
    }

    /// `value << n`, with the count confined as lowering confines it.
    fn shifted(value: HirExpr) -> HirExpr {
        let count = bit(BitOp::And, variable(), literal(31));
        bit(BitOp::Shl, value, count)
    }

    fn minus_one(value: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Sub,
                lhs: Box::new(value),
                rhs: Box::new(literal(1)),
                unified_ty: HirType::I32,
                div: Default::default(),
                signedness: Default::default(),
                exactness: Default::default(),
            }),
        )
    }

    fn either(then_expr: HirExpr, else_expr: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(node(HirType::Bool, HirExprKind::BoolLiteral(true))),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }),
        )
    }

    /// The mask on the count of the shift `e`.
    fn count_mask(e: &HirExpr) -> i128 {
        let HirExprKind::BitBinary(shift) = &e.kind else {
            panic!("expected a shift, found {:?}", e.kind);
        };
        let HirExprKind::BitBinary(confined) = &shift.rhs.kind else {
            panic!("expected a confined count, found {:?}", shift.rhs.kind);
        };
        let HirExprKind::IntLiteral(mask) = confined.rhs.kind else {
            panic!("expected a mask, found {:?}", confined.rhs.kind);
        };
        mask
    }

    #[test]
    fn test_adopt_shifted_width_moves_the_literal_and_the_count_to_the_target() {
        let cases = [
            (HirType::I64, 63),
            (HirType::U64, 63),
            (HirType::U32, 31),
            (HirType::I8, 7),
        ];
        for (target, mask) in cases {
            let mut e = shifted(literal(1));
            assert!(e.adopt_shifted_width(&target), "{target:?}");
            assert_eq!(e.ty, target);
            assert_eq!(count_mask(&e), mask, "{target:?}");
        }
    }

    #[test]
    fn test_adopt_shifted_width_retypes_the_operators_around_the_shift() {
        let mut e = minus_one(shifted(literal(1)));
        assert!(e.adopt_shifted_width(&HirType::I64));

        let HirExprKind::ArithBinary(difference) = &e.kind else {
            panic!("the operator is kept");
        };
        assert_eq!(difference.unified_ty, HirType::I64);
        assert_eq!(difference.rhs.ty, HirType::I64);
        assert_eq!(count_mask(&difference.lhs), 63);
    }

    #[test]
    fn test_adopt_shifted_width_reaches_both_arms_of_a_choice() {
        let mut e = either(shifted(literal(1)), literal(0));
        assert!(e.adopt_shifted_width(&HirType::I64));

        let HirExprKind::Ternary(choice) = &e.kind else {
            panic!("the choice is kept");
        };
        assert_eq!(count_mask(&choice.then_expr), 63);
        assert_eq!(choice.else_expr.ty, HirType::I64);
    }

    /// The count keeps its own type: only the window it is confined to moves.
    #[test]
    fn test_adopt_shifted_width_leaves_the_type_of_the_count() {
        let mut e = shifted(literal(1));
        e.adopt_shifted_width(&HirType::I64);
        let HirExprKind::BitBinary(shift) = &e.kind else {
            panic!("the shift is kept");
        };
        assert_eq!(shift.rhs.ty, HirType::I32);
    }

    #[test]
    fn test_adopt_shifted_width_refuses_a_typed_value() {
        let typed_shift = shifted(variable());
        let beside_a_value = bit(BitOp::Or, shifted(literal(1)), variable());
        for mut e in [typed_shift, beside_a_value] {
            assert!(!e.adopt_shifted_width(&HirType::I64));
            assert_eq!(e.ty, HirType::I32);
        }
    }

    #[test]
    fn test_adopt_shifted_width_refuses_a_literal_the_target_cannot_hold() {
        assert!(!shifted(literal(300)).adopt_shifted_width(&HirType::I8));
        assert!(!shifted(literal(-1)).adopt_shifted_width(&HirType::U64));
    }

    fn unary(op: UnaryOp, operand: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::Unary(HirUnaryExpr {
                op,
                operand: Box::new(operand),
                exactness: Default::default(),
            }),
        )
    }

    #[test]
    fn test_adopt_shifted_width_refuses_a_negation_on_an_unsigned_target() {
        let negated = || unary(UnaryOp::Neg, shifted(literal(1)));
        for unsigned in [HirType::U8, HirType::U32, HirType::U64] {
            for mut e in [
                negated(),
                minus_one(negated()),
                either(literal(1), negated()),
            ] {
                assert!(!e.adopt_shifted_width(&unsigned), "{unsigned:?}");
                assert_eq!(e.ty, HirType::I32, "a refusal changes nothing");
            }
        }
        assert!(negated().adopt_shifted_width(&HirType::I64));
    }

    #[test]
    fn test_adopt_shifted_width_takes_a_complement_on_an_unsigned_target() {
        let mut mask = unary(UnaryOp::BitNot, shifted(literal(1)));
        assert!(mask.adopt_shifted_width(&HirType::U64));
        assert_eq!(mask.ty, HirType::U64);
    }

    /// `value << count`, both written in the source.
    fn shifted_by(value: i128, count: i128) -> HirExpr {
        bit(BitOp::Shl, literal(value), literal(count))
    }

    #[test]
    fn test_adopt_shifted_width_takes_a_literal_count_below_the_new_width() {
        for (target, count) in [(HirType::U8, 7), (HirType::I16, 15), (HirType::I64, 31)] {
            let mut e = either(shifted_by(1, count), literal(1));
            assert!(e.adopt_shifted_width(&target), "{target:?} << {count}");
        }
    }

    #[test]
    fn test_adopt_shifted_width_refuses_a_literal_count_past_the_new_width() {
        let past_u8 = || shifted_by(1, 8);
        let constants = [
            past_u8(),
            either(past_u8(), literal(1)),
            either(literal(1), past_u8()),
            bit(BitOp::Or, shifted(literal(1)), past_u8()),
            bit(BitOp::Shl, past_u8(), literal(1)),
            minus_one(past_u8()),
        ];
        for mut e in constants {
            assert!(!e.adopt_shifted_width(&HirType::U8));
            assert_eq!(e.ty, HirType::I32, "a refusal changes nothing");
        }
    }

    #[test]
    fn test_adopt_shifted_width_leaves_a_constant_without_a_shift_and_a_float_target() {
        assert!(!minus_one(literal(5)).adopt_shifted_width(&HirType::I64));
        assert!(!shifted(literal(1)).adopt_shifted_width(&HirType::F64));
    }
}
