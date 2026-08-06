//! Interprocedural summary fixpoint — the assume-guarantee driver for the
//! difference-bound domain, over opaque procedure indices and keys (L0, R-09).
//!
//! A postcondition summary of one procedure feeds its callers; a caller's
//! summary may in turn feed *its* callers, and a recursion cycle closes the
//! loop. [`solve_interprocedural`] owns exactly that: the round iteration that
//! re-derives every procedure's summary from the current summaries until the
//! whole vector stabilises, plus the sound discard on non-convergence. It knows
//! nothing of what a procedure *is* — the caller's `transfer` runs the actual
//! per-procedure analysis (reading callee summaries, instantiating them with
//! [`super::rename`], absorbing them with [`super::tighten_into`]) and returns
//! that procedure's own [`Dbc`] summary. The kernel owns only the fixpoint.
//!
//! This is the **least**-fixpoint direction: it starts from "nothing proven" and
//! only adds what a callee summary justifies, so it cannot bootstrap a fact that
//! is mutually inductive with no unconditional base case. For those, reach for
//! [`crate::dataflow::gfp`] (guess-and-verify over a candidate set) or
//! [`crate::dataflow::loop_invariant`] (the same, around a loop).
//!
//! **Soundness discipline (paramount — a wrong summary is an OOB downstream).**
//! Start every summary at ⊤ (the empty [`Dbc`] — *nothing* proven) and let each
//! round only add edges a `transfer` can justify from the callee summaries then
//! in force. Every intermediate state is therefore sound (a subset of the true
//! fixpoint's edges — weaker, never stronger), and a solve that does not
//! converge within `max_rounds` returns [`None`]: a must-analysis trusts nothing
//! from a capped-out solve. The caller must treat `None` as "no interprocedural
//! fact" (keep every check).

use crate::dataflow::iterate_to_fixpoint;

use crate::relational::Dbc;

/// Drive the assume-guarantee summary fixpoint over `n` procedures
/// (`0..n`). Each round recomputes every procedure's summary with
/// `transfer(id, summaries)` — which reads the current summaries of the
/// procedures `id` calls, instantiates + absorbs them, runs `id`'s body
/// analysis, and returns `id`'s postcondition summary over its interface keys.
/// Iterates until the whole summary vector is stable between two rounds, or
/// `max_rounds` elapse.
///
/// Returns the converged summaries (`out[id]` = procedure `id`'s summary), or
/// [`None`] when the fixpoint did not converge within `max_rounds` — the sound
/// discard. `transfer` SHOULD be monotone (more callee information yields a
/// summary at least as tight) so the sequence tightens to a well-defined
/// fixpoint; termination is structural (the round cap) regardless.
pub fn solve_interprocedural<F>(n: usize, max_rounds: u32, transfer: F) -> Option<Vec<Dbc>>
where
    F: Fn(usize, &[Dbc]) -> Dbc,
{
    // Round 0: nothing proven anywhere (every summary ⊤ = the empty store).
    let init: Vec<Dbc> = (0..n).map(|_| Dbc::new()).collect();
    let fp = iterate_to_fixpoint(init, max_rounds, |cur| {
        (0..n).map(|id| transfer(id, cur)).collect()
    });
    fp.converged.then_some(fp.state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relational::{query_diff, rename, tighten_into, DiffKey, MaxBound};
    use std::collections::BTreeMap;

    fn edge(dbc: &mut Dbc, hi: u32, lo: u32, c: i128) {
        dbc.set(DiffKey::new(hi, lo), MaxBound(c));
    }

    #[test]
    fn test_solve_zero_procedures_is_empty() {
        let out = solve_interprocedural(0, 8, |_, _| Dbc::new()).expect("trivially converges");
        assert!(out.is_empty());
    }

    #[test]
    fn test_solve_propagates_a_callee_postcondition_to_its_caller() {
        // Two procedures. P0 is a leaf that unconditionally proves `k0 - k1 <= -1`
        // over its interface {0,1}. P1 calls P0, mapping P0's formals 0->10, 1->11,
        // and re-exports the instantiated edge as its own summary over {10, 11}.
        // The fixpoint must reach: P0 = {0-1<=-1}, P1 = {10-11<=-1}.
        let out = solve_interprocedural(2, 8, |id, summaries| {
            let mut s = Dbc::new();
            if id == 0 {
                edge(&mut s, 0, 1, -1);
            } else {
                // instantiate P0's summary at the call site and absorb it
                let map = BTreeMap::from([(0u32, 10u32), (1, 11)]);
                let inst = rename(&summaries[0], &map);
                tighten_into(&mut s, &inst);
            }
            s
        })
        .expect("acyclic chain converges");

        assert_eq!(query_diff(&out[0], 0, 1, 4), -1, "P0 proves its own edge");
        assert_eq!(
            query_diff(&out[1], 10, 11, 4),
            -1,
            "P1 inherits the instantiated callee postcondition"
        );
    }

    #[test]
    fn test_solve_needs_two_rounds_when_a_caller_precedes_its_callee() {
        // Same chain, but P0 (the caller) is index 0 and P1 (the leaf) is index 1,
        // so round 1 sees P1's summary still ⊤ and round 2 picks it up — proving
        // the driver iterates to a genuine fixpoint, not a single pass.
        let out = solve_interprocedural(2, 8, |id, summaries| {
            let mut s = Dbc::new();
            if id == 1 {
                edge(&mut s, 0, 1, -1); // the leaf
            } else {
                let map = BTreeMap::from([(0u32, 20u32), (1, 21)]);
                tighten_into(&mut s, &rename(&summaries[1], &map));
            }
            s
        })
        .expect("converges within the cap");
        assert_eq!(query_diff(&out[0], 20, 21, 4), -1);
    }

    #[test]
    fn test_solve_returns_none_when_it_never_converges() {
        // A transfer whose summary strictly tightens every round (an ever-smaller
        // bound) never stabilises; the driver must return None (sound discard),
        // never a half-computed state a must-analysis would wrongly trust.
        let out = solve_interprocedural(1, 5, |_, summaries| {
            let prev = query_diff(&summaries[0], 0, 1, 4);
            let next = if prev == crate::interval::POS_INF {
                0
            } else {
                prev - 1
            };
            let mut s = Dbc::new();
            edge(&mut s, 0, 1, next);
            s
        });
        assert!(out.is_none(), "a non-converging solve is discarded");
    }

    #[test]
    fn test_solve_converges_on_a_recursion_cycle() {
        // Mutually-referential procedures whose summaries reach a fixpoint. The
        // transfer is *monotone* (each round only adds edges): P0 always re-asserts
        // its own edge and absorbs P1's; P1 absorbs P0's. After both hold `0-1<=-1`
        // the next round reproduces it unchanged — stable.
        let out = solve_interprocedural(2, 8, |id, summaries| {
            let other = 1 - id;
            let mut s = Dbc::new();
            if id == 0 {
                edge(&mut s, 0, 1, -1);
            }
            tighten_into(&mut s, &summaries[other]);
            s
        })
        .expect("the cycle reaches a fixpoint");
        assert_eq!(query_diff(&out[0], 0, 1, 4), -1);
        assert_eq!(query_diff(&out[1], 0, 1, 4), -1);
    }
}
