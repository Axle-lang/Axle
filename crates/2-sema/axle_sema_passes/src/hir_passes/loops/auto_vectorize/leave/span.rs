//! The ranges the rewrite's own arithmetic is exact on.
//!
//! The vector loops are bounded by `hi - lo`, and by `hi + 1` for an inclusive
//! range, computed in the counter's width. Both wrap on a range the scalar
//! loop walks correctly: a first value above a far-negative last one, a last
//! value at the top of the type. A wrapped bound sends the vector loop, its
//! restated guards and the remainder over iterations the source never ran.
//!
//! Entry: the loop's bounds. Exit: the vector form behind the test that keeps
//! it to the ranges where that arithmetic is exact, the source loop on the
//! other side; or the vector form alone when the bounds prove it.

use axle_diagnostics::Span;
use axle_hir_core::ops::{ArithOp, CmpOp, LogicOp};
use axle_hir_core::ty::HirType;
use axle_interval::RangeInclusion;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirLogicBinary, HirRangeBinary};
use axle_hir::stmt::{
    HirBlock, HirElse, HirForOfStmt, HirForPattern, HirIfStmt, HirStmt, HirStmtKind,
};

use super::Emission;
use crate::hir_passes::loops::auto_vectorize::bounds::LaneSpan;
use crate::hir_passes::loops::auto_vectorize::site::LoopSite;
use crate::hir_passes::loops::auto_vectorize::Vectorizer;

/// What the bounds say, before the loop runs, about one premise of the range
/// arithmetic.
enum Premise {
    /// The bounds prove it.
    Holds,
    /// Only the running program can tell.
    Tested,
}

/// What the exactness test amounts to.
enum SpanGuard {
    /// Every premise holds before the loop runs: the vector form stands alone.
    Proven,
    /// The conjunction of the premises only the running program can tell.
    Tested(HirExpr),
    /// A premise only the running program can tell and the test for it cannot
    /// be written: the source loop is kept.
    Unprovable,
}

impl LoopSite {
    /// `hi - lo` cannot wrap: a first value of zero subtracts nothing, and
    /// between two literals a positive first value only shortens the distance.
    /// A negative first value lengthens it, possibly past the counter's width,
    /// so it is tested like a bound read at run time.
    fn distance_is_exact(&self) -> Premise {
        let exact = match self.lo.as_int_literal() {
            Some(0) => true,
            Some(first) => first > 0 && self.hi.as_int_literal().is_some(),
            None => false,
        };

        match exact {
            true => Premise::Holds,
            false => Premise::Tested,
        }
    }

    /// The first value is not negative, so a last value at or above it is at
    /// most the type's width away.
    fn starts_at_or_above_zero(&self) -> Premise {
        let signed = self
            .counter_ty
            .int_kind()
            .is_some_and(|kind| kind.is_signed());
        match (signed, self.lo.as_int_literal()) {
            (false, _) => Premise::Holds,
            (true, Some(first)) if first >= 0 => Premise::Holds,
            (true, Some(_) | None) => Premise::Tested,
        }
    }

    /// The value above the last one exists in the counter's type.
    fn end_is_representable(&self) -> Premise {
        match (self.inclusion, self.hi.as_int_literal(), self.counter_max()) {
            (RangeInclusion::Exclusive, _, _) => Premise::Holds,
            (RangeInclusion::Inclusive, Some(last), Some(max)) if last < max => Premise::Holds,
            (RangeInclusion::Inclusive, _, _) => Premise::Tested,
        }
    }

    /// The largest value the counter's type holds.
    fn counter_max(&self) -> Option<i128> {
        let kind = self.counter_ty.int_kind()?;
        let value_bits = match kind.is_signed() {
            true => kind.bits().checked_sub(1)?,
            false => kind.bits(),
        };
        1i128.checked_shl(value_bits).map(|above| above - 1)
    }
}

impl Vectorizer<'_> {
    /// `vector` behind the test of every premise the bounds do not prove, the
    /// source loop on the other side; `vector` alone when they prove them all.
    pub(super) fn within_exact_span(
        &mut self,
        emission: &Emission<'_>,
        vector: Vec<HirStmt>,
    ) -> Vec<HirStmt> {
        let span = emission.site.span;

        match self.exact_span_test(emission) {
            SpanGuard::Tested(condition) => {
                let source = self.source_loop(emission);
                let guarded = HirIfStmt {
                    condition,
                    then_block: HirBlock::new(vector, span),
                    else_arm: Some(HirElse::Block(HirBlock::new(vec![source], span))),
                };
                vec![HirStmt::new(HirStmtKind::If(guarded), span)]
            }
            SpanGuard::Proven => vector,
            SpanGuard::Unprovable => vec![self.source_loop(emission)],
        }
    }

    /// The conjunction of the premises only the running program can tell.
    fn exact_span_test(&mut self, emission: &Emission<'_>) -> SpanGuard {
        let span = emission.site.span;
        let ty = emission.site.counter_ty.clone();
        let mut tests = Vec::new();

        if let Premise::Tested = emission.site.distance_is_exact() {
            if let Premise::Tested = emission.site.starts_at_or_above_zero() {
                let zero = self.int_lit(0, &ty, span);
                tests.push(self.compare(
                    CmpOp::GreaterEq,
                    emission.site.lo.clone(),
                    zero,
                    &ty,
                    span,
                ));
            }

            let (last, first) = (emission.site.hi.clone(), emission.site.lo.clone());
            tests.push(self.compare(CmpOp::GreaterEq, last, first, &ty, span));
        }

        match (
            emission.site.end_is_representable(),
            emission.site.counter_max(),
        ) {
            (Premise::Holds, _) => {}
            (Premise::Tested, Some(max)) => {
                let top = self.int_lit(max, &ty, span);
                tests.push(self.compare(CmpOp::Less, emission.site.hi.clone(), top, &ty, span));
            }
            // Without the counter's top there is no value to compare against:
            // the vector form's `hi + 1` would wrap unguarded.
            (Premise::Tested, None) => return SpanGuard::Unprovable,
        }

        match tests.into_iter().reduce(|all, test| {
            self.build_expr(
                span,
                HirType::Bool,
                HirExprKind::LogicBinary(HirLogicBinary {
                    op: LogicOp::And,
                    lhs: Box::new(all),
                    rhs: Box::new(test),
                }),
            )
        }) {
            Some(condition) => SpanGuard::Tested(condition),
            None => SpanGuard::Proven,
        }
    }

    /// The loop as the source wrote it, every access under its own guard.
    fn source_loop(&mut self, emission: &Emission<'_>) -> HirStmt {
        let span = emission.site.span;
        let iterable = self.build_expr(
            span,
            HirType::Range(Box::new(emission.site.counter_ty.clone())),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: emission.site.inclusion.is_inclusive(),
                lo: Box::new(emission.site.lo.clone()),
                hi: Box::new(emission.site.hi.clone()),
                signedness: emission.site.range_signedness,
            }),
        );
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(emission.site.induction),
                iterable,
                body: emission.site.body.clone(),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            span,
        )
    }
}

/// The bounds the vector loops stop at, computed in the counter's width.
impl Vectorizer<'_> {
    /// The exclusive end of the range: `hi`, or `hi + 1` when inclusive.
    pub(super) fn range_end(&mut self, emission: &Emission<'_>) -> HirExpr {
        let span = emission.site.span;
        let ty = &emission.site.counter_ty;
        let hi = emission.site.hi.clone();

        match emission.site.inclusion {
            RangeInclusion::Inclusive => {
                let one = self.int_lit(1, ty, span);
                self.arith(ArithOp::Add, hi, one, ty, span)
            }
            RangeInclusion::Exclusive => hi,
        }
    }

    /// `n_vec = lo + ((hi - lo [+1 if inclusive]) / width) * width` — the
    /// largest multiple-of-`width` offset the vector loop covers. `lo` and `hi`
    /// are pure bounds the entry door checked, so duplicating them across the
    /// loop condition, the guards and the remainder is side-effect-free.
    ///
    /// The signed `/ width` truncation is load-bearing for the degenerate
    /// `hi < lo` span: the quotient is then at most zero, `n_vec` is at most
    /// `lo`, and both the vector loop and the remainder run zero times, as the
    /// scalar loop did.
    pub(super) fn build_n_vec(
        &mut self,
        lanes: LaneSpan<'_>,
        ty: &HirType,
        width: i128,
        span: Span,
    ) -> HirExpr {
        let LaneSpan { lo, hi, inclusion } = lanes;
        let distance = self.arith(ArithOp::Sub, hi.clone(), lo.clone(), ty, span);
        let count = match inclusion {
            RangeInclusion::Inclusive => {
                let one = self.int_lit(1, ty, span);
                self.arith(ArithOp::Add, distance, one, ty, span)
            }
            RangeInclusion::Exclusive => distance,
        };

        let divisor = self.int_lit(width, ty, span);
        let chunks = self.arith(ArithOp::Div, count, divisor, ty, span);
        let multiplier = self.int_lit(width, ty, span);
        let aligned = self.arith(ArithOp::Mul, chunks, multiplier, ty, span);

        self.arith(ArithOp::Add, lo.clone(), aligned, ty, span)
    }
}
