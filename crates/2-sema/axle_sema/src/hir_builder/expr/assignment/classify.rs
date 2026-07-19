//! Operator classifiers for compound assignment — map an AST binary
//! operator onto the arithmetic / bitwise / short-circuit family the
//! [`super::compound`] lowering routes on, plus the integer-operand
//! predicate the bitwise gate shares with the stand-alone bit operator.
//! Pure tables: no [`super::LowerCtx`], no diagnostics.

use axle_ast::expression::BinaryOp as AstBinaryOp;
use axle_hir::{ArithOp, BitOp, HirType};

/// The short-circuit compound family: `&&=`, `||=`, `??=`.
pub(super) enum LogicalCompound {
    And,
    Or,
    Coalesce,
}

pub(super) fn classify_logical(op: &AstBinaryOp) -> Option<LogicalCompound> {
    Some(match op {
        AstBinaryOp::And => LogicalCompound::And,
        AstBinaryOp::Or => LogicalCompound::Or,
        AstBinaryOp::NullCoalesce => LogicalCompound::Coalesce,
        _ => return None,
    })
}

pub(super) fn classify_arith(op: &AstBinaryOp) -> Option<ArithOp> {
    Some(match op {
        AstBinaryOp::Add => ArithOp::Add,
        AstBinaryOp::Sub => ArithOp::Sub,
        AstBinaryOp::Mul => ArithOp::Mul,
        AstBinaryOp::Div => ArithOp::Div,
        AstBinaryOp::Mod => ArithOp::Mod,
        _ => return None,
    })
}

/// `true` when `ty` is a legal operand for a bitwise compound, or an
/// already-errored placeholder (`Unit` / `Error`) that a prior pass
/// diagnosed — matching `binary::bit::is_integer_or_deferred` so the
/// compound and stand-alone bit paths reject the same operand set.
pub(super) fn is_integer_or_deferred(ty: &HirType) -> bool {
    ty.is_integer() || matches!(ty, HirType::Unit | HirType::Error)
}

pub(super) fn classify_bit(op: &AstBinaryOp) -> Option<BitOp> {
    Some(match op {
        AstBinaryOp::BitAnd => BitOp::And,
        AstBinaryOp::BitOr => BitOp::Or,
        AstBinaryOp::BitXor => BitOp::Xor,
        AstBinaryOp::ShiftLeft => BitOp::Shl,
        AstBinaryOp::ShiftRight => BitOp::Shr,
        AstBinaryOp::UShiftRight => BitOp::Ushr,
        _ => return None,
    })
}
