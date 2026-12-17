//! Which dividends the fold may read more than once.
//!
//! The fold reads the dividend twice and the sum built from it twice, so the
//! dividend is evaluated [`DIVIDEND_EVALUATIONS`] times. That is only the same
//! program when the expression has no effect and the same value each time, and
//! only affordable when it is small.
//!
//! Entry: the left operand of an admitted `%`. Exit: the gap that keeps it from
//! being read repeatedly, or none.

use axle_hir_core::ops::{ArithOp, BitOp};

use axle_hir::expr::{HirExpr, HirExprKind};

/// How many times the fold evaluates one dividend: the dividend itself and the
/// sum built from it are each read twice.
pub(super) const DIVIDEND_EVALUATIONS: usize = 4;

/// The most nodes a dividend may have. The fold evaluates it
/// [`DIVIDEND_EVALUATIONS`] times, so this bounds the code growth of one site;
/// a larger expression keeps its `%`.
const MAX_DIVIDEND_NODES: usize = 8;

/// What keeps a dividend from being evaluated several times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepeatGap {
    /// A node that is not an effect-free integer operation over locals,
    /// parameters and literals: a call, a read of memory, a division or
    /// remainder, a shift by a variable count.
    OperationNotRepeatable,
    /// The tree is effect-free but has more nodes than the fold may copy.
    TooManyNodes { nodes: usize },
}

impl RepeatGap {
    /// The gap in words, with the cap it was measured against.
    pub(super) fn describe(self) -> String {
        match self {
            RepeatGap::OperationNotRepeatable => {
                "it holds a call, a memory read, a division or remainder, or a shift by a variable count".to_string()
            }
            RepeatGap::TooManyNodes { nodes } => {
                format!("it has {nodes} nodes and the fold copies at most {MAX_DIVIDEND_NODES}")
            }
        }
    }
}

/// A dividend under inspection.
pub(super) struct Dividend<'a> {
    pub(super) expr: &'a HirExpr,
}

impl Dividend<'_> {
    /// The reason the expression is not a small tree of effect-free integer
    /// operations over locals, parameters and literals, or `None` when it is. A
    /// division or remainder is out (it can fault), and so is every read of
    /// memory or call.
    pub(super) fn repeat_gap(&self) -> Option<RepeatGap> {
        match self.node_count() {
            None => Some(RepeatGap::OperationNotRepeatable),
            Some(nodes) if nodes > MAX_DIVIDEND_NODES => Some(RepeatGap::TooManyNodes { nodes }),
            Some(_) => None,
        }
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
