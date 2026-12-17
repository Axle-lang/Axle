//! The two spellings of a reduction the front end leaves in a loop body: an
//! arithmetic or bitwise fold, `acc = acc op x`, and a running extremum,
//! `if (x > acc) { acc = x; }` or `acc = x > acc ? x : acc`.
//!
//! Entry: the accumulator's local and the HIR the body wrote. Exit: the
//! operator and the one operand the fold takes, or `None` when the HIR is some
//! other shape. Only the shape is read here; whether the fold may be split
//! into lanes is the engine's.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, BitOp, CmpOp};

use axle_hir::expr::{HirCmpBinary, HirExpr, HirExprKind};

use axle_sema_kernel::vectorize::ReduceOp;

/// A reduction the body spells: the operator and what it folds in.
pub(super) struct Fold<'h> {
    pub(super) op: ReduceOp,
    pub(super) operand: &'h HirExpr,
    /// The fold is an integer `+` or `*` whose running value traps when it
    /// leaves the width: lane accumulators wrap, and the element that overflowed
    /// the exact running value is not visible in them.
    pub(super) traps_on_overflow: bool,
}

impl<'h> Fold<'h> {
    /// `acc = acc op x` or `acc = x op acc`, for the operators that commute.
    pub(super) fn of_assignment(acc: LocalId, value: &'h HirExpr) -> Option<Self> {
        if let HirExprKind::ArithBinary(binary) = &value.kind {
            let op = match binary.op {
                ArithOp::Add => ReduceOp::Add,
                ArithOp::Mul => ReduceOp::Mul,
                ArithOp::Sub | ArithOp::Div | ArithOp::Mod => return None,
            };

            let operand = other_operand(acc, &binary.lhs, &binary.rhs)?;
            return Some(Self {
                op,
                operand,
                traps_on_overflow: !binary.is_modular_safe(),
            });
        }

        if let HirExprKind::BitBinary(binary) = &value.kind {
            let op = match binary.op {
                BitOp::And => ReduceOp::And,
                BitOp::Or => ReduceOp::Or,
                BitOp::Xor => ReduceOp::Xor,
                BitOp::Shl | BitOp::Shr | BitOp::Ushr => return None,
            };

            let operand = other_operand(acc, &binary.lhs, &binary.rhs)?;
            return Some(Self {
                op,
                operand,
                traps_on_overflow: false,
            });
        }

        let HirExprKind::Ternary(conditional) = &value.kind else {
            return None;
        };
        let HirExprKind::CmpBinary(comparison) = &conditional.cond.kind else {
            return None;
        };

        let kept = Some(&*conditional.else_expr);
        Self::of_extremum(acc, comparison, &conditional.then_expr, kept)
    }

    /// `if (cmp) { acc = taken }` — the accumulator kept when the test fails.
    pub(super) fn of_guarded_assignment(
        acc: LocalId,
        comparison: &'h HirCmpBinary,
        taken: &'h HirExpr,
    ) -> Option<Self> {
        Self::of_extremum(acc, comparison, taken, None)
    }

    /// A comparison of `x` against the accumulator that picks `x` or keeps the
    /// accumulator: a running maximum when `x` is taken for the larger, a
    /// running minimum when for the smaller. `kept` is the arm taken when the
    /// test fails, absent for a bare `if`.
    fn of_extremum(
        acc: LocalId,
        comparison: &'h HirCmpBinary,
        taken: &'h HirExpr,
        kept: Option<&'h HirExpr>,
    ) -> Option<Self> {
        let (candidate, relation) =
            match (comparison.lhs.is_local(acc), comparison.rhs.is_local(acc)) {
                (false, true) => (&*comparison.lhs, comparison.op),
                (true, false) => (&*comparison.rhs, comparison.op.mirrored()),
                (true, true) | (false, false) => return None,
            };
        let candidate_is_larger = match relation {
            CmpOp::Greater | CmpOp::GreaterEq => true,
            CmpOp::Less | CmpOp::LessEq => false,
            CmpOp::Eq | CmpOp::NotEq => return None,
        };

        let takes_candidate =
            taken.same_pure_value(candidate) && kept.is_none_or(|other| other.is_local(acc));
        let keeps_candidate_out =
            taken.is_local(acc) && kept.is_some_and(|other| other.same_pure_value(candidate));
        let op = match (takes_candidate, keeps_candidate_out, candidate_is_larger) {
            (true, _, true) | (false, true, false) => ReduceOp::Max,
            (true, _, false) | (false, true, true) => ReduceOp::Min,
            (false, false, _) => return None,
        };

        Some(Self {
            op,
            operand: candidate,
            traps_on_overflow: false,
        })
    }
}

/// The operand of `lhs op rhs` that is not the accumulator, when exactly one is.
fn other_operand<'h>(acc: LocalId, lhs: &'h HirExpr, rhs: &'h HirExpr) -> Option<&'h HirExpr> {
    match (lhs.is_local(acc), rhs.is_local(acc)) {
        (true, false) => Some(rhs),
        (false, true) => Some(lhs),
        (true, true) | (false, false) => None,
    }
}
