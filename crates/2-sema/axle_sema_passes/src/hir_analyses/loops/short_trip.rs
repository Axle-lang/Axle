//! Keep the vectoriser off a counting `while` whose guard intervals bound it
//! below the vector floor.
//!
//! Entry: `range` and `nonneg_params` filled [`HirProgram::loop_guard_ranges`],
//! and `loop_unroll` stamped every loop's directive. Exit: a `while` whose trip
//! count was unproven stores the ceiling the intervals prove as
//! `HirTripCount::AtMost`, and, when its directive is still
//! `LoopUnrollDirective::Inherit` and the ceiling is at most
//! [`AUTOVEC_MIN_TRIP_COUNT`], carries `NoVectorize`.
//!
//! # Why this is a pass of its own
//!
//! `trip_count` and `loop_unroll` run before the intervals exist, and the
//! intervals are what bound `while (i <= n)` when `n` is a parameter every call
//! site keeps small. `loop_unroll` is mandatory, so it may not depend on the
//! optional passes that compute them; this one is optional and runs after.
//!
//! # What qualifies
//!
//! `while (i < n)`, `while (i <= n)` and their mirrored spellings, where `i` is a
//! bare local that the body advances by a positive literal as its last statement
//! and writes nowhere else, and whose body has no `break` or `continue`. Then
//! iteration `k` starts with `i = i0 + k * step`, so the count is bounded by the
//! lowest `i0` the loop is entered with and the highest `n` any test sees.
//! Both intervals must be finite and non-negative: a negative one would make a
//! signed and an unsigned comparison disagree.
//!
//! # Which way it errs
//!
//! A loop this pass misses keeps the back end's default. A ceiling that were too
//! small would switch vectorisation off for a long loop, which costs speed and
//! nothing else; the directive only ever replaces `Inherit`, so no decision
//! another rule made is overwritten.
//!
//! # The threshold
//!
//! The comparison is inclusive: the ceiling is the *most* iterations the loop can
//! run, so a loop that can reach [`AUTOVEC_MIN_TRIP_COUNT`] mostly runs fewer, and
//! at the ceiling the vector body would run once and be followed by its scalar
//! epilogue. `loop_unroll` compares its stamped bound strictly: an upper bound
//! at the floor is not proven short, so the loop keeps its default.

use std::collections::HashMap;
use std::num::NonZeroU32;

use axle_common::limits::AUTOVEC_MIN_TRIP_COUNT;
use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::ops::CmpOp;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::HirTripCount;
use axle_interval::{Interval, POS_INF};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirLoopGuardRanges, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirWhileStmt};
use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::int::ty_range::int_type_range;
use axle_sema_facts::loops::counted::{step_delta, trailing_step, writes_in_expr, writes_to};
use axle_sema_facts::place::addr_taken::{self, AddressTaken};
use axle_sema_kernel::vectorize::TripEvidence;

/// The name this pass files its journal lines under.
const PASS_NAME: &str = "short_trip";

/// Walk every function body and refine each counting `while` the guard
/// intervals bound below the vector floor.
pub(crate) fn run(program: &mut HirProgram) {
    if program.loop_guard_ranges.is_empty() {
        return;
    }

    let guards = &program.loop_guard_ranges;
    for f in program.functions.iter_mut() {
        let mut refiner = ShortLoopRefiner {
            guards,
            address_taken: addr_taken::collect(&f.body),
        };
        refiner.visit_block(&mut f.body);
    }
}

struct ShortLoopRefiner<'a> {
    guards: &'a HashMap<HirNodeId, HirLoopGuardRanges>,
    address_taken: AddressTaken,
}

impl HirVisitMut for ShortLoopRefiner<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::While(w) = &mut stmt.kind {
            self.refine(w);
        }
        // Canonical descent, so a loop nested in a body or a branch arm is
        // reached as the sibling per-loop stamps reach it.
        walk_hir_stmt_mut(self, stmt);
    }
}

impl ShortLoopRefiner<'_> {
    fn refine(&self, w: &mut HirWhileStmt) {
        if !matches!(w.meta.trip_count, HirTripCount::Unknown) {
            return;
        }

        let Some(ranges) = self.guards.get(&w.condition.id) else {
            return;
        };

        let Some(ceiling) = trip_ceiling(w, ranges, &self.address_taken) else {
            return;
        };

        stamp_ceiling(w, ceiling);

        if !TripEvidence::Ceiling(ceiling).is_below_floor(AUTOVEC_MIN_TRIP_COUNT) {
            return;
        }

        if w.meta.refine_inherited_to_no_vectorize() {
            file_refinement(w.condition.id, ceiling);
        }
    }
}

/// Store the proven ceiling where every later reader looks for a trip bound
/// ([`HirLoopMeta::trip_count`]), whether or not it is short enough to switch
/// vectorisation off: the intervals that prove it exist only after `trip_count`
/// ran, and a bound kept in this pass alone is a bound no other pass can read.
/// The loop is `Unknown` here (the caller checked), so nothing tighter is lost.
/// A ceiling of zero has no `AtMost` form and is not stored.
fn stamp_ceiling(w: &mut HirWhileStmt, ceiling: u64) {
    let Some(bound) = u32::try_from(ceiling).ok().and_then(NonZeroU32::new) else {
        return;
    };
    w.meta.set_trip_count(HirTripCount::AtMost(bound));
    let guard = w.condition.id;
    record(move || Decision {
        pass: PASS_NAME,
        function: None,
        node: Some(guard),
        subject: Subject::TripCount,
        outcome: Outcome::Applied(Reason::StaticRangeBelowLength),
        detail: ceiling_detail(ceiling),
    });
}

/// File the refinement. A declined vectorisation is the journal's word for a
/// `NoVectorize` stamped on a short trip count, whichever rule proved it.
fn file_refinement(guard: HirNodeId, ceiling: u64) {
    record(move || Decision {
        pass: PASS_NAME,
        function: None,
        node: Some(guard),
        subject: Subject::TripCount,
        outcome: Outcome::Declined(Blocker::TripCountBelowVectorFloor),
        detail: ceiling_detail(ceiling),
    });
}

/// The journal's wording for a proven ceiling, shared by both of its lines.
fn ceiling_detail(ceiling: u64) -> String {
    format!("the guard intervals bound the loop to at most {ceiling} iterations")
}

/// The most iterations `w` can run, or `None` when its shape or its intervals do
/// not prove one.
fn trip_ceiling(
    w: &HirWhileStmt,
    ranges: &HirLoopGuardRanges,
    address_taken: &AddressTaken,
) -> Option<u64> {
    let climb = Climb::of(&w.condition, ranges)?;
    let (step_expr, before_step) = trailing_step(&w.body)?;
    let step = u64::try_from(step_delta(step_expr, climb.counter)?)
        .ok()
        .filter(|step| *step >= 1)?;
    let advanced_only_by_its_step = writes_to(climb.counter, before_step, &[&w.condition]) == 0
        && writes_in_expr(climb.counter, step_expr) == 1
        && !address_taken.locals.contains(&climb.counter);
    if !advanced_only_by_its_step || w.body.can_break_or_continue() {
        return None;
    }
    climb.iterations(i128::from(step))
}

/// A guard that compares a counter against a limit, with what is known of each.
struct Climb {
    counter: LocalId,
    /// `true` for `<=` / `>=`: the counter may equal the limit and still run.
    inclusive: bool,
    /// The lowest value the counter holds when the loop is entered.
    start_lo: i128,
    /// The highest value the limit holds at any test.
    limit_hi: i128,
    /// The highest value the counter's own type holds.
    counter_type_hi: i128,
}

impl Climb {
    /// Read the counter, the direction and the two bounds off the guard and the
    /// intervals filed for it. The counter must be the bare local on the small
    /// side of the comparison; the other side may be any expression, since only
    /// its interval is used.
    fn of(guard: &HirExpr, ranges: &HirLoopGuardRanges) -> Option<Self> {
        let HirExprKind::CmpBinary(cmp) = &guard.kind else {
            return None;
        };

        let first = ranges.first_test;
        let every = ranges.every_test;
        let (counter, inclusive, start, limit) = match cmp.op {
            CmpOp::Less => (&cmp.lhs, false, first.lhs, every.rhs),
            CmpOp::LessEq => (&cmp.lhs, true, first.lhs, every.rhs),
            CmpOp::Greater => (&cmp.rhs, false, first.rhs, every.lhs),
            CmpOp::GreaterEq => (&cmp.rhs, true, first.rhs, every.lhs),
            CmpOp::Eq | CmpOp::NotEq => return None,
        };

        let HirExprKind::Local(counter_id) = counter.kind else {
            return None;
        };

        let (start_lo, _) = endpoints(start)?;
        let (limit_lo, limit_hi) = endpoints(limit)?;
        let (_, counter_type_hi) = endpoints(int_type_range(&counter.ty)?)?;
        if start_lo < 0 || limit_lo < 0 || limit_hi == POS_INF {
            return None;
        }

        Some(Self {
            counter: counter_id,
            inclusive,
            start_lo,
            limit_hi,
            counter_type_hi,
        })
    }

    /// The iterations a counter advancing by `step` can complete.
    ///
    /// `None` when the counter's next value could leave its type: it would wrap
    /// below the limit and the loop would not end when the arithmetic says.
    fn iterations(&self, step: i128) -> Option<u64> {
        if self.limit_hi.checked_add(step)? > self.counter_type_hi {
            return None;
        }

        let span = self.limit_hi - self.start_lo;
        let count = match (self.inclusive, span) {
            (true, span) if span < 0 => 0,
            (true, span) => span / step + 1,
            (false, span) if span <= 0 => 0,
            (false, span) => (span + step - 1) / step,
        };
        u64::try_from(count).ok()
    }
}

/// The `(lo, hi)` of a non-empty interval. An empty one is a state no execution
/// reaches, so it proves nothing about a trip count.
fn endpoints(interval: Interval) -> Option<(i128, i128)> {
    match interval {
        Interval::Range { lo, hi } => Some((lo, hi)),
        Interval::Empty => None,
    }
}

#[cfg(test)]
mod tests;
