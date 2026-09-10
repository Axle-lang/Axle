//! The `for (i of L..n)` hoister — recognises the range shape, then hands
//! off to the shared body scan / commit.

use axle_hir::decision::Blocker;
use axle_hir::{HirExprKind, HirForOfStmt, HirForPattern, LocalId, NodeIdAllocator};

use super::bound_invariance::bound_is_invariant;
use super::keys::nonneg_literal;
use super::scan::{commit_hoist, scan_body};
use super::verdict::loop_declined;

/// Try to hoist the per-iteration `arr[i]` guards of a `for (i of L..n)`
/// loop into a single preheader precheck. A no-op unless the range shape,
/// the bound, and every candidate array pass the soundness gate.
pub(super) fn hoist_for_of(fo: &mut HirForOfStmt, ids: &mut NodeIdAllocator) {
    let Some(induction) = hoistable_shape(fo) else {
        return;
    };
    let HirExprKind::RangeBinary(rb) = &fo.iterable.kind else {
        return;
    };
    let bound = (*rb.hi).clone();

    let facts = scan_body(induction, &fo.body);
    // A user call / concurrency op / buffer release in the body → the array
    // could move or be freed under the hoisted precheck.
    if let Some(relocator) = facts.relocator {
        loop_declined(&bound, Blocker::LoopContainsCall, relocator);
        return;
    }
    // The bound is re-evaluated each iteration but prechecked once; it must
    // be loop-invariant, else the loop could run past the prechecked length.
    if !bound_is_invariant(&bound, &facts.mutated) {
        loop_declined(
            &bound,
            Blocker::BoundNotLoopInvariant,
            "the body writes a place the range bound reads",
        );
        return;
    }
    fo.bounds_prechecks = commit_hoist(induction, facts, &bound, &mut fo.body, ids);
}

/// The induction variable of a hoistable `for (i of L..n)`: an identifier
/// pattern, an **exclusive** range, and a non-negative literal lower bound
/// (peeling a value-preserving widening cast). `None` disqualifies the loop.
///
/// Soundness of the guard elision this enables rests on the induction being
/// stepped **monotonically inside `[L, hi)`** and never reassigned by the
/// body: the range engine carries `i` in an LLVM phi and
/// `hir_builder::stmt::loops::declare_iter_binding` declares it
/// `Mutability::Const`, so the const-assignment check (E-code) rejects any
/// `i = …` in the body — the body cannot push `i` out of range. Combined with
/// the non-negative literal `L` (`i >= 0`) and the loop-invariant exclusive
/// bound (`i < hi`, re-checked by [`bound_is_invariant`]), `0 <= i < hi`
/// holds every iteration, so the single preheader precheck against `hi`
/// covers every elided `arr[i]`. A mutable induction (or an inclusive range,
/// or a variable `L`) would break that chain — hence the shape gate here.
fn hoistable_shape(fo: &HirForOfStmt) -> Option<LocalId> {
    let HirForPattern::Identifier(induction) = &fo.pattern else {
        return None;
    };
    let HirExprKind::RangeBinary(rb) = &fo.iterable.kind else {
        return None;
    };
    if rb.inclusive {
        return None;
    }
    // A non-negative literal lower bound (peeling `0 as i64`) ⇒ `i >= 0`.
    nonneg_literal(&rb.lo).map(|_| *induction)
}

#[cfg(test)]
mod tests {
    use axle_hir::CastKind;

    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirBoundsPrecheck, HirExpr, HirLoopMeta, HirNodeId, HirRangeBinary, HirType,
    };

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn cast_i64(inner: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(inner),
                to: HirType::I64,
                kind: CastKind::IntWidening,
                signedness: Default::default(),
                narrowing_fit: Default::default(),
            }),
        )
    }

    fn for_of(lo: HirExpr, hi: HirExpr, inclusive: bool) -> HirForOfStmt {
        let range = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive,
                lo: Box::new(lo),
                hi: Box::new(hi),
                signedness: Default::default(),
            }),
        );
        HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(7)),
            iterable: range,
            body: HirBlock::empty(Span::dummy()),
            bounds_prechecks: Vec::<HirBoundsPrecheck>::new(),
            has_outer_continue: false,
            meta: HirLoopMeta::default(),
        }
    }

    #[test]
    fn shape_accepts_exclusive_range_from_zero() {
        let fo = for_of(int(0), local(0), false);
        assert_eq!(hoistable_shape(&fo), Some(LocalId::new(7)));
    }

    #[test]
    fn shape_accepts_widening_cast_lower_bound() {
        // `(0 as i64)..n` — the idiomatic stdlib i64 range.
        let fo = for_of(cast_i64(int(0)), local(0), false);
        assert_eq!(hoistable_shape(&fo), Some(LocalId::new(7)));
    }

    #[test]
    fn shape_rejects_inclusive_range() {
        let fo = for_of(int(0), local(0), true);
        assert_eq!(hoistable_shape(&fo), None);
    }

    #[test]
    fn shape_rejects_negative_lower_bound() {
        let fo = for_of(int(-1), local(0), false);
        assert_eq!(hoistable_shape(&fo), None);
    }

    #[test]
    fn shape_rejects_non_literal_lower_bound() {
        let fo = for_of(local(1), local(0), false);
        assert_eq!(hoistable_shape(&fo), None);
    }
}
