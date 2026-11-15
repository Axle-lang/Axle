//! Co-inductive loop invariants — *assume at the header, verify around the
//! loop*, the driver for a fact that holds **because** it holds.
//!
//! # The shape no least fixpoint can reach
//!
//! A forward least fixpoint starts from "nothing proven" and only ever adds
//! what the incoming path already establishes. That is exactly wrong for a
//! loop-carried relation whose only justification is *itself on the previous
//! iteration*: the body cannot re-derive `x ≤ y` at the back edge unless `x ≤
//! y` held at the header, and it does not hold at the header until the back
//! edge supplies it.
//!
//! The least fixpoint sees the pre-loop path prove it once, the body's own
//! arithmetic drift lose it, and the header `meet(pre-loop, back-edge)` drop it
//! — every iteration after the first is unproven. No amount of merge pinning
//! recovers an edge the incoming path already lost.
//!
//! The co-inductive answer runs the other way. **Guess** the invariant at the
//! header, run the body *under that assumption*, and **verify** the back edge
//! still establishes it. If it does, the guess is self-supporting and sound by
//! induction over iterations: it holds on entry (the pre-loop path), and each
//! iteration preserves it.
//!
//! If it does not, drop it and re-run — a candidate whose support came only
//! from a dropped sibling falls in the next round.
//!
//! # Soundness (paramount — a wrongly-retained invariant is an OOB downstream)
//!
//! The contract that makes a survivor trustworthy is that it was verified
//! **under the very set returned**, not under some larger intermediate guess.
//!
//! The active set only ever shrinks, so on return every survivor's last
//! verification ran against a superset of the answer — and the final confirming
//! round ran against the answer itself. Three ways out, all fail-closed:
//!
//! - a candidate the solve does not re-establish is **dropped**;
//! - a `solve` that reports [`None`] (its dataflow did not converge, the body was
//!   unmodellable) drops **every** candidate — the kernel cannot attribute the
//!   failure to one of them, so it trusts none;
//! - a refinement that exceeds `max_rounds` drops **every** candidate — a
//!   capped-out refinement has not reached a fixpoint, so no survivor's
//!   verification is against the returned set.
//!
//! Language-agnostic (L0, R-09): a candidate is a bare index in `0..n`. The
//! kernel never learns that one means `hsize ≤ heap.size()`, nor where the
//! header is — the caller's `solve` owns injecting the assumed set into its own
//! transfer and reading the back-edge verdict back out.

use crate::dataflow::gfp::refine_greatest_fixpoint_batch;

/// The outcome of a co-inductive refinement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopInvariants {
    /// Per candidate, whether it survived — verified under this very mask. All
    /// `false` when the refinement failed closed.
    pub active: Vec<bool>,
    /// How many `solve` calls the refinement made.
    pub rounds: u32,
    /// Whether a genuine fixpoint was reached. `false` means the result was
    /// discarded (`active` is all-`false`); a caller must not read anything into
    /// the candidates in that case.
    pub converged: bool,
}

impl LoopInvariants {
    /// The fail-closed outcome: nothing proven, after `rounds` solves.
    fn discarded(n: usize, rounds: u32) -> Self {
        LoopInvariants {
            active: vec![false; n],
            rounds,
            converged: false,
        }
    }

    /// `true` when some candidate survived — the only case worth consuming.
    pub fn any(&self) -> bool {
        self.active.iter().any(|&a| a)
    }
}

/// Refine a candidate set of loop invariants to its greatest self-supporting
/// subset: assume them all at the header, `solve`, drop the ones the back edge
/// does not re-establish, repeat until a round removes nothing.
///
/// `solve(assumed)` is the caller's whole analysis for one round. It receives
/// the current active mask — which candidates to inject at the loop header —
/// and returns, per candidate, whether the solved state **re-establishes** it
/// around the loop, or [`None`] when the solve itself cannot be trusted
/// (non-convergent dataflow, unmodellable body).
///
/// It is called once per round, never once per candidate, because a round's
/// cost is one dataflow solve shared by every candidate.
///
/// # Termination
/// The active set strictly shrinks each non-final round, so a fixpoint is
/// reached in at most `n + 1` solves regardless of what `solve` reports.
///
/// `max_rounds` is therefore a **compile-latency** guard, not a correctness one:
/// pass `n as u32 + 1` (or a limits constant) and it is never hit. Exceeding it
/// discards the result.
///
/// # Contract
/// `solve` MUST return exactly `n` verdicts; a shorter vector reads as
/// "unverified" past its end (fail-closed). `solve` SHOULD be monotone — a
/// larger assumed set yields at least as many verdicts — for the answer to be
/// the unique greatest fixpoint.
pub fn assume_verify_loop_invariants<F>(n: usize, max_rounds: u32, mut solve: F) -> LoopInvariants
where
    F: FnMut(&[bool]) -> Option<Vec<bool>>,
{
    if n == 0 {
        // Vacuously a fixpoint: there is nothing to assume, so nothing to verify.
        return LoopInvariants {
            active: Vec::new(),
            rounds: 0,
            converged: true,
        };
    }
    let mut rounds: u32 = 0;

    // Either failure mode latches: once set, every later round rejects
    // everything so the refinement settles immediately on the empty set instead
    // of burning more solves, and the outcome is reported as discarded.
    let mut untrusted = false;
    let mut over_budget = false;
    let active = refine_greatest_fixpoint_batch(n, |assumed| {
        if untrusted || over_budget {
            return vec![false; n];
        }
        if rounds >= max_rounds {
            over_budget = true;
            return vec![false; n];
        }
        rounds += 1;
        match solve(assumed) {
            Some(verdicts) => verdicts,
            None => {
                // The solve is untrustworthy under this assumption set, and the
                // kernel cannot attribute the failure to any one candidate —
                // drop them all, and do not solve again.
                untrusted = true;
                vec![false; n]
            }
        }
    });
    if untrusted || over_budget {
        return LoopInvariants::discarded(n, rounds);
    }
    LoopInvariants {
        active,
        rounds,
        converged: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A candidate that supports itself once assumed — the shape a least
    /// fixpoint cannot reach. `deps[c]` must all be assumed for `c` to verify.
    fn solver(deps: &[Vec<usize>]) -> impl FnMut(&[bool]) -> Option<Vec<bool>> + '_ {
        move |assumed: &[bool]| {
            Some(
                (0..deps.len())
                    .map(|c| {
                        deps[c]
                            .iter()
                            .all(|&d| assumed.get(d).copied().unwrap_or(false))
                    })
                    .collect(),
            )
        }
    }

    #[test]
    fn test_a_self_supporting_invariant_survives_where_a_least_fixpoint_never_starts() {
        // The dijkstra shape in miniature: candidate 0 re-establishes itself at
        // the back edge ONLY under its own assumption. A least fixpoint from
        // "nothing proven" never gets to assume it, so it would never hold; the
        // co-inductive guess does, and the verification confirms it.
        let deps = vec![vec![0usize]];
        let out = assume_verify_loop_invariants(1, 4, solver(&deps));
        assert!(out.converged);
        assert_eq!(out.active, vec![true], "the self-supporting guess is kept");
        assert!(out.any());
    }

    #[test]
    fn test_a_candidate_the_back_edge_does_not_re_establish_is_dropped() {
        // The anti-OOB direction: an invariant the loop breaks must NOT survive.
        let out = assume_verify_loop_invariants(2, 8, |_| Some(vec![true, false]));
        assert!(out.converged);
        assert_eq!(out.active, vec![true, false]);
    }

    #[test]
    fn test_a_mutually_supporting_pair_survives_and_a_broken_one_cascades() {
        // c0 ↔ c1 support each other; c2 needs c3, which never verifies. c3
        // falls, then c2 — and the mutual pair is untouched by the cascade.
        let deps = vec![vec![1], vec![0], vec![3], vec![4]]; // 4 is out of range
        let out = assume_verify_loop_invariants(4, 8, solver(&deps));
        assert!(out.converged);
        assert_eq!(out.active, vec![true, true, false, false]);
    }

    #[test]
    fn test_every_survivor_is_verified_under_the_returned_set() {
        // THE co-inductive contract. Whatever the dependency shape, re-running
        // `solve` one more time against the answer must re-confirm every
        // survivor — otherwise a survivor was only ever verified under a larger
        // guess that has since been refuted, and trusting it is an OOB.
        let mut seed: u64 = 0xDEADBEEFCAFEF00D;
        let mut rng = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..300 {
            let n = (rng() % 6) as usize + 1;
            let deps: Vec<Vec<usize>> = (0..n)
                .map(|_| (0..n).filter(|_| rng() % 3 == 0).collect())
                .collect();
            let out = assume_verify_loop_invariants(n, n as u32 + 1, solver(&deps));
            assert!(out.converged, "must converge within n+1 rounds");
            for (c, (survived, dep)) in out.active.iter().zip(&deps).enumerate() {
                let re_verified = dep.iter().all(|&d| out.active[d]);
                assert!(
                    !survived || re_verified,
                    "survivor {c} is not verified under the returned set: \
                     deps={deps:?} active={:?}",
                    out.active
                );
            }
        }
    }

    #[test]
    fn test_a_non_converging_solve_drops_every_candidate() {
        // `None` = the caller's dataflow did not converge. The kernel cannot
        // attribute that to one candidate, so it trusts none — and does not
        // burn another solve.
        let mut calls = 0;
        let out = assume_verify_loop_invariants(3, 8, |_| {
            calls += 1;
            None
        });
        assert!(!out.converged, "a discarded refinement is not a fixpoint");
        assert_eq!(out.active, vec![false; 3]);
        assert!(!out.any());
        assert_eq!(calls, 1, "an untrustworthy solve is not retried");
    }

    #[test]
    fn test_a_solve_that_fails_only_after_narrowing_still_fails_closed() {
        // The first round verifies everything; the second (after no change…)
        // — force a shrink first, then have the solve go untrustworthy. Nothing
        // may survive from the earlier, larger guess.
        let mut round = 0;
        let out = assume_verify_loop_invariants(2, 8, |_| {
            round += 1;
            match round {
                1 => Some(vec![true, false]), // drops c1 ⇒ another round follows
                _ => None,                    // now untrustworthy
            }
        });
        assert!(!out.converged);
        assert_eq!(
            out.active,
            vec![false, false],
            "c0 was verified under a set that is no longer confirmable"
        );
    }

    #[test]
    fn test_exceeding_the_round_budget_discards_everything() {
        // A latency guard, and it must fail closed: a capped-out refinement has
        // not reached a fixpoint, so no survivor is verified against the answer.
        // A 4-long collapse chain needs 5 rounds; allow 2.
        let deps = [vec![1], vec![2], vec![3], vec![]];
        let base_ok = [true, true, true, false];
        let out = assume_verify_loop_invariants(4, 2, |assumed| {
            Some(
                (0..4)
                    .map(|c| base_ok[c] && deps[c].iter().all(|&d| assumed[d]))
                    .collect(),
            )
        });
        assert!(!out.converged);
        assert_eq!(out.active, vec![false; 4]);
    }

    #[test]
    fn test_a_budget_of_n_plus_one_is_never_hit() {
        // Termination is structural: the set strictly shrinks each non-final
        // round, so `n + 1` solves always suffice. The worst case is a full
        // collapse chain, one drop per round plus the confirming round.
        let deps = [vec![1], vec![2], vec![3], vec![]];
        let base_ok = [true, true, true, false];
        let out = assume_verify_loop_invariants(4, 5, |assumed| {
            Some(
                (0..4)
                    .map(|c| base_ok[c] && deps[c].iter().all(|&d| assumed[d]))
                    .collect(),
            )
        });
        assert!(out.converged);
        assert_eq!(out.active, vec![false; 4]);
        assert!(out.rounds <= 5, "rounds={} exceeded n+1", out.rounds);
    }

    #[test]
    fn test_a_missing_verdict_is_unverified() {
        // Fail-closed on a short verdict vector — a candidate the solve forgot
        // to address must not be kept.
        let out = assume_verify_loop_invariants(3, 8, |_| Some(vec![true]));
        assert!(out.converged);
        assert_eq!(out.active, vec![true, false, false]);
    }

    #[test]
    fn test_no_candidates_is_a_vacuous_fixpoint_with_no_solve() {
        let mut calls = 0;
        let out = assume_verify_loop_invariants(0, 8, |_| {
            calls += 1;
            Some(Vec::new())
        });
        assert!(out.converged);
        assert!(out.active.is_empty());
        assert!(!out.any());
        assert_eq!(calls, 0, "nothing to verify ⇒ no solve is run");
    }

    #[test]
    fn test_loop_invariant_the_first_round_assumes_every_candidate() {
        let mut first_assumption: Option<Vec<bool>> = None;
        let out = assume_verify_loop_invariants(2, 8, |assumed| {
            if first_assumption.is_none() {
                first_assumption = Some(assumed.to_vec());
            }
            Some(vec![true, true])
        });
        assert!(out.converged);
        assert_eq!(first_assumption, Some(vec![true, true]));
    }

    #[test]
    fn test_loop_invariant_a_zero_round_budget_discards_before_any_solve() {
        let mut calls = 0;
        let out = assume_verify_loop_invariants(3, 0, |_| {
            calls += 1;
            Some(vec![true; 3])
        });
        assert!(!out.converged);
        assert_eq!(out.rounds, 0);
        assert_eq!(calls, 0, "the budget is checked before the solve runs");
    }

    #[test]
    fn test_loop_invariant_a_confirming_round_past_the_budget_discards_the_drop_that_fit() {
        let out = assume_verify_loop_invariants(2, 1, |_| Some(vec![true, false]));
        assert!(
            !out.converged,
            "the drop needed a second solve the budget does not allow"
        );
        assert_eq!(out.active, vec![false, false]);
    }

    #[test]
    fn test_loop_invariant_no_candidates_converges_even_with_no_budget() {
        let out = assume_verify_loop_invariants(0, 0, |_| Some(Vec::new()));
        assert!(out.converged);
        assert_eq!(out.rounds, 0);
    }

    #[test]
    fn test_loop_invariant_an_all_dropped_fixpoint_reports_no_survivor() {
        let out = assume_verify_loop_invariants(2, 8, |_| Some(vec![false, false]));
        assert!(out.converged, "a verified empty set is a genuine fixpoint");
        assert!(!out.any());
    }

    #[test]
    fn test_loop_invariant_a_collapse_chain_of_three_takes_exactly_four_solves() {
        let deps = [vec![1usize], vec![2usize], Vec::<usize>::new()];
        let base_ok = [true, true, false];
        let out = assume_verify_loop_invariants(3, 4, |assumed| {
            Some(
                (0..3)
                    .map(|c| base_ok[c] && deps[c].iter().all(|&d| assumed[d]))
                    .collect(),
            )
        });
        assert!(out.converged);
        assert_eq!(
            out.rounds, 4,
            "n + 1 solves for a chain that drops one link per round"
        );
        assert_eq!(out.active, vec![false; 3]);
    }
}
