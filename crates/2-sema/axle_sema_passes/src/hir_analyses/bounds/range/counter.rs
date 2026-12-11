//! The bound a counted `for-of` puts on a counter its body steps, and on its own
//! trip count.
//!
//! A local the body moves by a literal in one statement of its own
//! (`c += 1`, `c++`, `c = c + 3`) and writes nowhere else takes at most one step
//! per iteration. A `for v of lo..hi` runs at most `hi - lo` times, so at the head
//! of every iteration, and after the loop, the counter lies within
//! `[c0, c0 + step * trips]` (mirrored for a negative step), where `c0` is what it
//! held on entry. Widening alone loses that: the fixpoint sends an incremented
//! local to `[c0, +∞)`, and every `c + 1` after it keeps its overflow check.
//!
//! Entry: the environment after the iterable is evaluated. Exit: one
//! [`CounterPin`] per counter whose entry value and trip count are both bounded
//! on the side the step moves it; anything else — a second write, a step under a
//! branch or in a nested statement, an unbounded range, an address-taken local —
//! yields no pin and leaves the loop to the widening.
//!
//! Which way it errs: a pin is a *meet*, applied where the loop head is formed.
//! A body that exits early or skips the step takes fewer steps than the ceiling,
//! so the bound stays true; it is only ever looser than the exact one. The
//! step recogniser, the write count and the trip arithmetic are
//! `axle_sema_facts::loops`'s and the kernel interval's, not restated here.

use std::num::NonZeroU32;

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::HirTripCount;
use axle_interval::{Interval, RangeInclusion, NEG_INF, POS_INF};

use axle_hir::expr::HirExprKind;
use axle_hir::stmt::{HirForOfStmt, HirForPattern, HirStmtKind};

use axle_sema_facts::loops::counted::writes_in_block;
use axle_sema_facts::loops::cursor::whole_statement_step;

use super::env::{env_get, env_set, Env};
use super::eval_pure::eval_pure;
use super::RangeCtx;

/// An interval a loop-carried counter is held to at the loop head.
pub(super) struct CounterPin {
    pub(super) local: LocalId,
    pub(super) bound: Interval,
}

impl CounterPin {
    /// Meet the counter's entry in `env` with the pin. An empty meet — the
    /// environment already contradicts the bound — leaves the entry alone rather
    /// than recording an unreachable state as a fact.
    pub(super) fn confine(&self, ctx: &RangeCtx, env: &mut Env) {
        let held = env_get(env, ctx, self.local).meet(self.bound);
        if !held.is_empty() {
            env_set(env, ctx, self.local, held);
        }
    }
}

/// The pins of the counters `fo`'s body steps, read against the entry `env`,
/// given the loop's `ceiling` ([`trip_ceiling`], computed once by the caller).
pub(super) fn counter_pins(
    ctx: &RangeCtx,
    env: &Env,
    fo: &HirForOfStmt,
    ceiling: Option<i128>,
) -> Vec<CounterPin> {
    let HirForPattern::Identifier(induction) = &fo.pattern else {
        return Vec::new();
    };
    let Some(trips) = ceiling else {
        return Vec::new();
    };
    let statements = fo.body.stmts.iter().filter_map(|stmt| {
        let HirStmtKind::Expression(expression) = &stmt.kind else {
            return None;
        };
        Some(expression)
    });
    statements
        .chain(fo.body.result.as_deref())
        .filter_map(whole_statement_step)
        .filter(|step| step.local != *induction)
        .filter(|step| writes_in_block(step.local, &fo.body, &[]) == 1)
        .filter_map(|step| pin_after_trips(ctx, env, step.local, step.step, trips))
        .collect()
}

/// Stamp the loop's trip count from its `ceiling` ([`trip_ceiling`]), the case
/// `trip_count`'s literal reading cannot reach: `0..n` with `n` bounded by a
/// window or a guard.
///
/// Only a bound the loop did not already carry is written — an unclassified loop,
/// or a tighter ceiling than one an earlier interpretation filed — so a literal
/// range keeps its exact count. `AtMost` is an upper bound, and a loop that may
/// run no time at all stamps nothing, since `AtMost` cannot say zero.
pub(super) fn stamp_trip_ceiling(fo: &mut HirForOfStmt, ceiling: Option<i128>) {
    let Some(ceiling) = ceiling else {
        return;
    };
    let Some(bound) = u32::try_from(ceiling).ok().and_then(NonZeroU32::new) else {
        return;
    };
    if let Some(count) = tightened(fo.meta.trip_count, bound) {
        fo.meta.set_trip_count(count);
    }
}

/// The count `bound` improves `held` to, or `None` when `held` is already as
/// tight: an unclassified loop takes any bound, a classified one only a smaller.
fn tightened(held: HirTripCount, bound: NonZeroU32) -> Option<HirTripCount> {
    match held {
        HirTripCount::Unknown => Some(HirTripCount::AtMost(bound)),
        HirTripCount::AtMost(already) if bound < already => Some(HirTripCount::AtMost(bound)),
        HirTripCount::AtMost(_) => None,
    }
}

/// The most iterations `for v of lo..hi` can run, or `None` when either end is
/// unbounded on the side that grows the count. The ends are read here; the
/// arithmetic over them is the kernel's.
pub(super) fn trip_ceiling(ctx: &RangeCtx, env: &Env, fo: &HirForOfStmt) -> Option<i128> {
    let HirExprKind::RangeBinary(range) = &fo.iterable.kind else {
        return None;
    };
    let lo = eval_pure(ctx, env, &range.lo);
    let hi = eval_pure(ctx, env, &range.hi);
    let inclusion = match range.inclusive {
        true => RangeInclusion::Inclusive,
        false => RangeInclusion::Exclusive,
    };
    axle_interval::trip_ceiling(lo, hi, inclusion)
}

/// The pin of `local` after at most `trips` steps of `step`, from the interval
/// it holds on entry.
fn pin_after_trips(
    ctx: &RangeCtx,
    env: &Env,
    local: LocalId,
    step: i128,
    trips: i128,
) -> Option<CounterPin> {
    let Interval::Range { lo, hi } = env_get(env, ctx, local) else {
        return None;
    };
    let movement = step.checked_mul(trips)?;
    let bound = match movement >= 0 {
        true => {
            if hi == POS_INF {
                return None;
            }
            Interval::range(lo, hi.checked_add(movement)?)
        }
        false => {
            if lo == NEG_INF {
                return None;
            }
            Interval::range(lo.checked_add(movement)?, hi)
        }
    };
    Some(CounterPin { local, bound })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use axle_hir_core::ops::UnaryOp;
    use axle_hir_core::verdict::{ArithFit, HirTripCount};

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::stmt::{HirStmt, HirStmtKind};
    use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

    use super::tightened;
    use crate::tests::analyze_code_without_transforms;
    use crate::Transform;

    /// The trip count stamped on every `for-of` of one function, in source order.
    struct TripCounts(Vec<HirTripCount>);

    impl HirVisit for TripCounts {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::ForOf(fo) = &stmt.kind {
                self.0.push(fo.meta.trip_count);
            }
            walk_hir_stmt(self, stmt);
        }
    }

    fn trip_counts_of(source: &str) -> Vec<HirTripCount> {
        let program = analyze_code_without_transforms(
            source,
            &[Transform::AutoVectorize, Transform::InlineTrivial],
        )
        .expect("the fixture compiles");
        let f = program
            .functions
            .iter()
            .find(|f| f.name == "f")
            .expect("the fixture declares `f`");
        let mut counts = TripCounts(Vec::new());
        counts.visit_block(&f.body);
        counts.0
    }

    fn at_most(n: u32) -> HirTripCount {
        HirTripCount::AtMost(NonZeroU32::new(n).expect("a fixture ceiling is positive"))
    }

    #[test]
    fn test_stamp_trip_ceiling_bounded_end_stamps_the_window_ceiling() {
        let counts = trip_counts_of(
            "fn f(n : i32<0..6>) : i32 { var c : i32 = 0; for (i of 0..n) { c += 1; } return c; }",
        );
        assert_eq!(counts, vec![at_most(5)]);
    }

    #[test]
    fn test_stamp_trip_ceiling_inclusive_bounded_end_counts_the_last_value() {
        let counts = trip_counts_of(
            "fn f(n : i32<0..6>) : i32 { var c : i32 = 0; for (i of 0..=n) { c += 1; } return c; }",
        );
        assert_eq!(counts, vec![at_most(6)]);
    }

    #[test]
    fn test_stamp_trip_ceiling_unbounded_end_stamps_nothing() {
        let counts = trip_counts_of(
            "fn f(n : i32) : i32 { var c : i32 = 0; for (i of 0..n) { c += 1; } return c; }",
        );
        assert_eq!(counts, vec![HirTripCount::Unknown]);
    }

    #[test]
    fn test_stamp_trip_ceiling_literal_range_keeps_its_exact_count() {
        let counts = trip_counts_of(
            "fn f() : i32 { var c : i32 = 0; for (i of 0..128) { c += 1; } return c; }",
        );
        assert_eq!(counts, vec![at_most(128)]);
    }

    /// A bound only replaces what it improves on: the non-overwrite branch is what
    /// keeps a literal range's exact count when the interval ceiling is looser.
    #[test]
    fn test_tightened_keeps_a_tighter_held_count_and_takes_a_tighter_bound() {
        let bound = |n: u32| NonZeroU32::new(n).expect("a fixture ceiling is positive");
        assert_eq!(tightened(HirTripCount::Unknown, bound(9)), Some(at_most(9)));
        assert_eq!(tightened(at_most(5), bound(128)), None);
        assert_eq!(tightened(at_most(5), bound(5)), None);
        assert_eq!(tightened(at_most(128), bound(5)), Some(at_most(5)));
    }

    /// The proof stamped on every integer operation of one function, in source
    /// order: `+ - *`, `+= -= *=`, `++ --` and unary `-`.
    struct Fits(Vec<ArithFit>);

    impl HirVisit for Fits {
        fn visit_expr(&mut self, expr: &HirExpr) {
            match &expr.kind {
                HirExprKind::ArithBinary(b) => self.0.push(b.exactness.fit.value),
                HirExprKind::Compound(c) => self.0.push(c.exactness.fit.value),
                HirExprKind::IncDec(d) => self.0.push(d.exactness.fit.value),
                HirExprKind::Unary(u) if u.op == UnaryOp::Neg => self.0.push(u.exactness.fit.value),
                _ => {}
            }
            walk_hir_expr(self, expr);
        }
    }

    fn fits_of(source: &str) -> Vec<ArithFit> {
        let program = analyze_code_without_transforms(
            source,
            &[Transform::AutoVectorize, Transform::InlineTrivial],
        )
        .expect("the fixture compiles");
        let f = program
            .functions
            .iter()
            .find(|f| f.name == "f")
            .expect("the fixture declares `f`");
        let mut fits = Fits(Vec::new());
        fits.visit_block(&f.body);
        fits.0
    }

    #[test]
    fn test_counter_pin_compound_step_in_a_counted_loop_is_proven() {
        let fits =
            fits_of("fn f() : i32 { var c : i32 = 0; for (i of 0..128) { c += 1; } return c; }");
        assert_eq!(fits, vec![ArithFit::ProvenBothWays]);
    }

    #[test]
    fn test_counter_pin_increment_in_a_counted_loop_is_proven() {
        let fits =
            fits_of("fn f() : i32 { var c : i32 = 0; for (i of 0..128) { c++; } return c; }");
        assert_eq!(fits, vec![ArithFit::ProvenBothWays]);
    }

    #[test]
    fn test_counter_pin_spelled_addition_in_a_counted_loop_is_proven() {
        let fits =
            fits_of("fn f() : i32 { var c : i32 = 0; for (i of 0..128) { c = c + 1; } return c; }");
        assert_eq!(fits, vec![ArithFit::ProvenBothWays]);
    }

    #[test]
    fn test_counter_pin_second_write_leaves_the_steps_unproven() {
        let fits = fits_of(
            "fn f() : i32 { var c : i32 = 0; for (i of 0..128) { c += 1; c += 1; } return c; }",
        );
        assert_eq!(fits, vec![ArithFit::Unproven, ArithFit::Unproven]);
    }

    #[test]
    fn test_counter_pin_step_under_a_branch_is_unproven() {
        let fits = fits_of(
            "fn f(flag : bool) : i32 { var c : i32 = 0; \
             for (i of 0..128) { if (flag) { c += 1; } } return c; }",
        );
        assert_eq!(fits, vec![ArithFit::Unproven]);
    }

    #[test]
    fn test_counter_pin_unbounded_range_is_unproven() {
        let fits = fits_of(
            "fn f(n : i32) : i32 { var c : i32 = 0; for (i of 0..n) { c += 1; } return c; }",
        );
        assert_eq!(fits, vec![ArithFit::Unproven]);
    }

    #[test]
    fn test_counter_pin_loop_without_a_trip_count_is_unproven() {
        let fits = fits_of(
            "fn f(flag : bool) : i32 { var c : i32 = 0; while (flag) { c += 1; } return c; }",
        );
        assert_eq!(fits, vec![ArithFit::Unproven]);
    }

    #[test]
    fn test_counter_pin_trip_count_past_the_width_is_unproven() {
        let fits =
            fits_of("fn f() : i8 { var c : i8 = 0; for (i of 0..200) { c += 1; } return c; }");
        assert_eq!(fits, vec![ArithFit::Unproven]);
    }

    #[test]
    fn test_guard_bound_increment_below_a_signed_limit_is_proven() {
        let fits =
            fits_of("fn f(n : i32) : i32 { var i : i32 = 0; while (i < n) { i++; } return i; }");
        assert_eq!(fits, vec![ArithFit::ProvenBothWays]);
    }

    #[test]
    fn test_neg_of_a_value_above_the_minimum_is_proven() {
        let fits =
            fits_of("fn f(x : i32) : i32 { if (x > -100 && x < 100) { return -x; } return 0; }");
        assert_eq!(fits, vec![ArithFit::Proven]);
    }

    #[test]
    fn test_neg_of_an_unconstrained_value_is_unproven() {
        let fits = fits_of("fn f(x : i32) : i32 { return -x; }");
        assert_eq!(fits, vec![ArithFit::Unproven]);
    }
}
