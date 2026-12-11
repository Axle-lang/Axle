//! Which dividends the fold may read more than once.
//!
//! The fold reads the dividend twice and the sum built from it twice, so the
//! dividend is evaluated four times. That is only the same program when the
//! expression has no effect and the same value each time, and only affordable
//! when it is small.
//!
//! Entry: the left operand of an admitted `%`. Exit: a yes/no.

use axle_hir_core::ops::{ArithOp, BitOp};

use axle_hir::expr::{HirExpr, HirExprKind};

/// The most nodes a dividend may have. The fold reads it four times, so this
/// bounds the code growth of one site; a larger expression keeps its `%`.
const MAX_DIVIDEND_NODES: usize = 8;

/// A dividend under inspection.
pub(super) struct Dividend<'a> {
    pub(super) expr: &'a HirExpr,
}

impl Dividend<'_> {
    /// Whether the expression is a small tree of effect-free integer operations
    /// over locals, parameters and literals. A division or remainder is out
    /// (it can fault), and so is every read of memory or call.
    pub(super) fn can_be_read_repeatedly(&self) -> bool {
        self.node_count()
            .is_some_and(|nodes| nodes <= MAX_DIVIDEND_NODES)
    }

    /// The node count when the whole tree is of the admitted shape, `None` at
    /// the first node that is not. Every kind of expression not named is
    /// refused, so a new one starts out unproven and keeps its `%`.
    fn node_count(&self) -> Option<usize> {
        match &self.expr.kind {
            HirExprKind::IntLiteral(_) | HirExprKind::Local(_) | HirExprKind::Param(_) => Some(1),
            HirExprKind::ArithBinary(b) => match b.op {
                ArithOp::Add | ArithOp::Sub | ArithOp::Mul => Self::sum_of(&b.lhs, &b.rhs),
                ArithOp::Div | ArithOp::Mod => None,
            },
            HirExprKind::BitBinary(b) => match b.op {
                BitOp::And | BitOp::Or | BitOp::Xor => Self::sum_of(&b.lhs, &b.rhs),
                BitOp::Shl | BitOp::Shr | BitOp::Ushr => {
                    let count_is_literal = matches!(b.rhs.kind, HirExprKind::IntLiteral(_));
                    count_is_literal
                        .then(|| Self::sum_of(&b.lhs, &b.rhs))
                        .flatten()
                }
            },
            _ => None,
        }
    }

    /// One node plus its two operands, when both operands are of the admitted
    /// shape.
    fn sum_of(lhs: &HirExpr, rhs: &HirExpr) -> Option<usize> {
        let left = Dividend { expr: lhs }.node_count()?;
        let right = Dividend { expr: rhs }.node_count()?;
        Some(1 + left + right)
    }
}
