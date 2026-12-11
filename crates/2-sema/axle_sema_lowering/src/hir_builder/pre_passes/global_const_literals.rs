//! The literals of the constant grammar, and how a literal takes its type.
//!
//! Pipeline role: the leaf half of the global-initialiser evaluator
//! (`global_const_eval`). Entry: a literal and the type offered to it, if any.
//! Exit: a [`FoldedConst`] whose type is the offered one when the literal can
//! take it, and the literal's own otherwise. A literal reports nothing but an
//! integer outside its type's window; whether the finished value suits the
//! slot is `global_const_eval`'s question.
//!
//! # Which type reaches a literal
//!
//! A literal has no type of its own, and a local binding says what that means:
//! the declared type reaches an expression made **only** of literals and
//! operators (`let x : i8 = 100 + 20`), and a literal written beside an
//! **unsigned** operand takes that operand's type (`u + 255` is a `u32`
//! operation). Beside a signed or a float operand it keeps the type its value
//! gives it and the two meet at the wider, so `a + 100` over an `i8` is an
//! `i32` operation whose result no `i8` slot accepts. [`LiteralKind`] answers
//! both questions for a whole subtree, so `(1 << 4) - 1` and `15` are typed by
//! the same rule.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::expression::{Expression, ExpressionKind, UnaryOp};
use axle_hir::program::HirConstValue;

use super::folded_const::FoldedConst;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::leaves::literals;

/// What kind of number an expression made only of literals is.
#[derive(Clone, Copy)]
pub(super) enum LiteralKind {
    Integer,
    Float,
}

impl LiteralKind {
    /// The kind of number `expr` is when every leaf of it is a number written
    /// without a type (`8`, `-8`, `~8`, `1 << 4`, `2.5`), `None` for anything
    /// else. A float among integers makes the whole a float.
    pub(super) fn of(expr: &Expression) -> Option<Self> {
        match &expr.kind {
            ExpressionKind::IntLiteral(_) => Some(Self::Integer),
            ExpressionKind::FloatLiteral(_) => Some(Self::Float),
            ExpressionKind::Unary {
                op: UnaryOp::Negate | UnaryOp::BitNot,
                operand,
            } => Self::of(operand),
            ExpressionKind::Binary { left, op, right } if op.keeps_operand_type() => {
                let left_kind = Self::of(left)?;
                let right_kind = Self::of(right)?;
                Some(left_kind.joined_with(right_kind))
            }
            _ => None,
        }
    }

    /// The type the slot offers `expr`: it reaches an expression made only of
    /// literals, an integer slot an integer one and a float slot a float one. A
    /// float slot does not turn `7 / 2` into a float division, any more than it
    /// does for a local binding.
    pub(super) fn slot_hint<'a>(
        expr: &Expression,
        slot: Option<&'a HirType>,
    ) -> Option<&'a HirType> {
        let kind = Self::of(expr)?;
        slot.filter(|slot| kind.takes_from_slot(slot))
    }

    /// The type offered to `expr` as the operand written beside one of type
    /// `partner`: the partner's when `expr` is made only of literals and the
    /// partner is unsigned, the slot's offer otherwise.
    pub(super) fn hint_beside<'a>(
        expr: &Expression,
        partner: &'a HirType,
        slot: Option<&'a HirType>,
    ) -> Option<&'a HirType> {
        match Self::of(expr) {
            Some(kind) if kind.takes_from_partner(partner) => Some(partner),
            _ => slot,
        }
    }

    fn joined_with(self, other: Self) -> Self {
        match (self, other) {
            (Self::Integer, Self::Integer) => Self::Integer,
            (Self::Integer, Self::Float)
            | (Self::Float, Self::Integer)
            | (Self::Float, Self::Float) => Self::Float,
        }
    }

    fn takes_from_slot(self, slot: &HirType) -> bool {
        match self {
            Self::Integer => slot.is_integer(),
            Self::Float => slot.is_float(),
        }
    }

    /// Only an unsigned operand pulls an integer literal in: against a signed
    /// one the promotion already accepts the literal, and typing it with the
    /// operand's width would change what the expression computes.
    fn takes_from_partner(self, partner: &HirType) -> bool {
        match self {
            Self::Integer => partner.int_kind().is_some_and(|kind| !kind.is_signed()),
            Self::Float => false,
        }
    }
}

/// An integer literal, typed by the hint when it is an integer type and by the
/// value otherwise (`i32`, then `i64`, then `u64`), and range-checked against
/// the type it got.
pub(super) fn fold_int_literal(
    ctx: &mut LowerCtx,
    hint: Option<&HirType>,
    value: i128,
    span: Span,
) -> FoldedConst {
    let ty = match hint {
        Some(slot) if slot.is_integer() => slot.clone(),
        _ => literals::untyped_int_type(value),
    };
    FoldedConst::int_in_range(ctx, ty, value, span)
}

/// A float literal: `f32` when the hint is, `f64` otherwise.
pub(super) fn fold_float_literal(hint: Option<&HirType>, value: f64) -> FoldedConst {
    let ty = match hint {
        Some(HirType::F32) => HirType::F32,
        _ => HirType::F64,
    };
    FoldedConst::float(ty, value)
}

/// A `bool` literal.
pub(super) fn fold_bool_literal(value: bool) -> FoldedConst {
    FoldedConst::boolean(value)
}

/// A `char` literal.
pub(super) fn fold_char_literal(value: char) -> FoldedConst {
    FoldedConst {
        ty: HirType::Char,
        value: HirConstValue::Char(value),
    }
}

/// A string literal, interned so equal text is one id.
pub(super) fn fold_string_literal(ctx: &mut LowerCtx, text: &str) -> FoldedConst {
    let id = ctx.intern_string(text.to_string());
    FoldedConst {
        ty: HirType::String,
        value: HirConstValue::Str(id),
    }
}
