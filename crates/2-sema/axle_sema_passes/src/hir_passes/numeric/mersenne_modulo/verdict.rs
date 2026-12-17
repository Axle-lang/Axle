//! What the pass concludes about one expression: not a remainder it considers,
//! a remainder it refuses for one premise, or a remainder it folds.
//!
//! Entry: any expression. Exit: a [`Verdict`] carrying the divisor, the proven
//! interval and the binary payload of an admitted site, or the first premise a
//! considered site lacks, in the order a reader would repair them. The rewrite
//! and the journal both read this one value, so the line filed is the decision
//! taken.

use axle_common::IntKind;
use axle_hir_core::ops::ArithOp;
use axle_interval::Interval;

use axle_hir::expr::{HirArithBinary, HirExpr, HirExprKind};

use super::dividend::{Dividend, RepeatGap};
use super::divisor::{DivisorRefusal, MersenneDivisor};

/// The premise a `%` lacks to be folded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    /// The dividend, the unified operand type and the result are not one type.
    OperandTypesDiffer,
    /// The divisor is not an integer literal.
    DivisorNotLiteral,
    /// The divisor literal is not a divisor the fold applies to in `kind`.
    Divisor {
        literal: i128,
        kind: IntKind,
        why: DivisorRefusal,
    },
    /// `range` recorded no interval for the dividend.
    DividendRangeNotProven,
    /// The recorded interval is not inside the window the fold is exact on.
    DividendOutsideExactWindow {
        proven: Interval,
        divisor: MersenneDivisor,
    },
    /// The dividend may not be evaluated four times.
    DividendNotCheapToRepeat { gap: RepeatGap },
}

/// A `%` the fold applies to, with the evidence it was admitted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Admission {
    pub(super) divisor: MersenneDivisor,
    pub(super) proven: Interval,
}

/// The pass's conclusion about one expression.
#[derive(Debug)]
pub(super) enum Verdict<'a> {
    /// Not an integer remainder: nothing here was ever a candidate.
    NotASite,
    /// A remainder the fold does not apply to, for this premise.
    Refused(Refusal),
    /// A remainder the fold applies to, with the binary node the fold rewrites.
    Admitted(Admission, &'a mut HirArithBinary),
}

impl<'a> Verdict<'a> {
    /// The verdict for `expr`, carrying the binary the fold rewrites when it
    /// is admitted.
    pub(super) fn of(expr: &'a mut HirExpr) -> Self {
        let HirExprKind::ArithBinary(binary) = &mut expr.kind else {
            return Verdict::NotASite;
        };
        if binary.op != ArithOp::Mod {
            return Verdict::NotASite;
        }
        let Some(kind) = expr.ty.int_kind() else {
            return Verdict::NotASite;
        };
        let one_type = binary.unified_ty == expr.ty && binary.lhs.ty == expr.ty;
        if !one_type {
            return Verdict::Refused(Refusal::OperandTypesDiffer);
        }
        let Some(literal) = binary.rhs.as_int_literal() else {
            return Verdict::Refused(Refusal::DivisorNotLiteral);
        };
        let divisor = match MersenneDivisor::of_literal(literal, kind) {
            Ok(divisor) => divisor,
            Err(why) => return Verdict::Refused(Refusal::Divisor { literal, kind, why }),
        };
        let Some(proven) = binary.div_facts().lhs_range.value.interval() else {
            return Verdict::Refused(Refusal::DividendRangeNotProven);
        };
        if !divisor.admits(proven, kind) {
            return Verdict::Refused(Refusal::DividendOutsideExactWindow { proven, divisor });
        }
        match (Dividend { expr: &binary.lhs }).repeat_gap() {
            Some(gap) => Verdict::Refused(Refusal::DividendNotCheapToRepeat { gap }),
            None => Verdict::Admitted(Admission { divisor, proven }, binary),
        }
    }
}
