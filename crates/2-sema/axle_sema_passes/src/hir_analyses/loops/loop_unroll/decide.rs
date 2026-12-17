//! The two decision ladders: one for loops that carry an induction local
//! (`for-of`), one for loops that do not (`while`, `do-while`, C-style `for`).
//!
//! Both are pure — a verdict is a function of the source hint, the stamped trip
//! count and the loop's shape — and both return the [`Cause`] beside the
//! directive, so the journal files the rule that fired rather than a reason
//! inferred from the directive afterwards.

use axle_common::limits::{
    AUTOVEC_INTERLEAVE_FACTOR_NONZERO, AUTOVEC_MIN_TRIP_COUNT, RANDOM_ACCESS_UNROLL_FACTOR_NONZERO,
};
use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::{HirTripCount, LoopUnrollDirective};

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBlock, HirLoopMeta, LoopRole};

use axle_sema_kernel::vectorize::TripEvidence;

use super::verdict::{Cause, Verdict};
use super::{boost_cost, nested, random_access, small_unroll, strided};

/// `true` when the loop is proven to run fewer times than a vector rewrite
/// needs to pay for itself.
///
/// Reads the bound `trip_count` stamped rather than re-deriving one, and reads
/// the same threshold `auto_vectorize` gates its own rewrite on
/// ([`AUTOVEC_MIN_TRIP_COUNT`]) — one number, so "too small to vectorise" cannot
/// mean two things. An unproven loop (`Unknown`) is not short: the default is to
/// leave the back end alone. A bound that only the interval analyses prove is
/// `short_trip`'s, which runs later and compares a ceiling inclusively.
///
/// `AtMost` is the exact span of a literal range or an upper bound from a
/// bounded slot or a counting `while`. Reading it as `Exact` keeps the
/// comparison strict, so a bound sitting on the floor is not called short: the
/// loop may reach the floor, and only a bound strictly below it is proven too
/// short.
fn too_short_to_vectorize(trip_count: HirTripCount) -> bool {
    match trip_count {
        HirTripCount::Unknown => false,
        HirTripCount::AtMost(n) => {
            TripEvidence::Exact(u64::from(n.get())).is_below_floor(AUTOVEC_MIN_TRIP_COUNT)
        }
    }
}

/// Decision for `while` / `do-while` / `for`: no induction local is
/// available, so the random-access boost never applies.
///
/// Order: source hint, too-short trip count, the vector main loop
/// `auto_vectorize` emitted, strided scatter, default. The vector main loop's
/// trip count sits at or above the threshold the short test reads, so asking
/// the short question first never disables it.
pub(super) fn decide_no_induction(meta: &HirLoopMeta, body: &HirBlock) -> Verdict {
    if let Some(hint) = meta.vectorize_hint {
        return Verdict::new(LoopUnrollDirective::Source(hint), Cause::SourceAnnotation);
    }

    if too_short_to_vectorize(meta.trip_count) {
        return Verdict::new(
            LoopUnrollDirective::NoVectorize,
            Cause::TripCountBelowVectorFloor,
        );
    }

    if meta.role == LoopRole::VectorMain {
        return Verdict::new(
            LoopUnrollDirective::Boost(AUTOVEC_INTERLEAVE_FACTOR_NONZERO),
            Cause::VectorMainLoop,
        );
    }

    if strided::is_strided_scatter(body) {
        return Verdict::new(LoopUnrollDirective::NoVectorize, Cause::StridedScatter);
    }
    Verdict::new(LoopUnrollDirective::Inherit, Cause::NoRuleApplies)
}

/// Decision for `for-of`.
///
/// Order: source hint, small constant range over a heavy inner loop, too-short
/// trip count, non-affine indexed read in a cheap call-free body, default. The
/// nest test precedes the short test because a short outer loop around a heavy
/// inner one is also "too short to vectorise", and answering that first would
/// stamp `NoVectorize` and leave the outer unroll the cap exists to stop.
pub(super) fn decide_for_with_induction(
    meta: &HirLoopMeta,
    iterable: &HirExpr,
    body: &HirBlock,
    induction: Option<LocalId>,
) -> Verdict {
    if let Some(hint) = meta.vectorize_hint {
        return Verdict::new(LoopUnrollDirective::Source(hint), Cause::SourceAnnotation);
    }

    if small_unroll::is_small_const_zero_to_n(iterable) && nested::contains_heavy_inner_loop(body) {
        return Verdict::new(
            LoopUnrollDirective::Disable,
            Cause::SmallRangeOverHeavyInnerLoop,
        );
    }

    if too_short_to_vectorize(meta.trip_count) {
        return Verdict::new(
            LoopUnrollDirective::NoVectorize,
            Cause::TripCountBelowVectorFloor,
        );
    }

    if is_gather_body(body, induction) {
        return Verdict::new(
            LoopUnrollDirective::Boost(RANDOM_ACCESS_UNROLL_FACTOR_NONZERO),
            Cause::GatherBody,
        );
    }
    Verdict::new(LoopUnrollDirective::Inherit, Cause::NoRuleApplies)
}

/// A body that reads through an index other than the induction local, small
/// and call-free enough for the interleave to pay. Without an induction local
/// there is no index to call non-affine, so the answer is no.
fn is_gather_body(body: &HirBlock, induction: Option<LocalId>) -> bool {
    induction.is_some_and(|induction| {
        random_access::has_non_affine_indexed_read(body, induction)
            && boost_cost::body_earns_boost(body)
    })
}

#[cfg(test)]
mod tests;
