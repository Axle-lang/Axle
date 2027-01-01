//! Greatest-fixpoint refinement over a finite candidate set — the
//! *guess-and-verify* driver an assume-guarantee analysis needs when the facts
//! it wants are **mutually inductive with no unconditional base case**.
//!
//! A least fixpoint from ⊤ ("nothing proven") can never bootstrap such a set:
//! neither candidate proves its half until the other already holds.
//!
//! The greatest fixpoint runs the other way — start with **every** candidate
//! active (the optimistic guess), then repeatedly drop the ones that do not
//! survive under the current set, until a round removes nothing. What remains
//! is a genuine fixpoint: every survivor was verified under the very set
//! returned.
//!
//! Three entry points, same algebra, differing in how a round is costed and how a
//! candidate is named: [`refine_greatest_fixpoint`] asks one candidate at a time,
//! [`refine_greatest_fixpoint_batch`] asks for the whole verdict vector at once, and
//! [`shrink_fixpoint`] keeps the set by the caller's own ids.
//!
//! Reach for the batch form whenever deciding a candidate is *expensive and
//! shared* — verifying N class-invariant edges costs one dataflow solve per
//! method, not one per (edge × method), so a per-candidate predicate would
//! re-run the same solve N times per round.
//!
//! **Soundness (paramount — a wrongly-retained candidate is an OOB
//! downstream).** The active set only ever shrinks, so the iteration descends a
//! finite lattice and terminates in `≤ n` rounds. A candidate that never
//! survives is dropped (fail-closed).
//!
//! A `survives` that credits more than it can justify only ever *keeps* a
//! candidate it should have dropped — that is the caller's soundness burden,
//! not the driver's.
//!
//! Language-agnostic (L0, R-09): a candidate is a bare index in `0..n`; the
//! kernel never learns what one means.

use std::collections::HashSet;
use std::hash::Hash;

/// The largest subset of `candidates` whose members all survive over that very subset: start
/// from every candidate, and drop the ones `survives(candidate, &standing)` refuses until a
/// whole pass drops none.
///
/// The dual of [`grow_fixpoint`](super::grow_fixpoint). Members that only rest on each other
/// stay out of a growing set, for want of a first one, and stand in this one. Reach for it
/// when a member may be assumed while it is being checked.
///
/// # Contract
/// `survives` SHOULD be **monotone**: a candidate dropped over a set is dropped over every
/// smaller one. The passes end whatever it answers, since each but the last drops a member,
/// and the last one confirmed every survivor over the set returned.
pub fn shrink_fixpoint<N, F>(candidates: &[N], mut survives: F) -> HashSet<N>
where
    N: Copy + Eq + Hash,
    F: FnMut(N, &HashSet<N>) -> bool,
{
    let mut standing: HashSet<N> = candidates.iter().copied().collect();
    loop {
        let before = standing.len();
        for &candidate in candidates {
            if standing.contains(&candidate) && !survives(candidate, &standing) {
                standing.remove(&candidate);
            }
        }
        if standing.len() == before {
            return standing;
        }
    }
}

/// Greatest-fixpoint refinement where **one round decides every candidate at
/// once**: `verify(active)` receives the current active mask and returns the
/// per-candidate verdict vector for that same snapshot.
///
/// This is the primitive form. Every candidate in a round is judged against the
/// *same* active set, so the result is order-independent, and the caller pays
/// whatever shared setup a round needs (a dataflow solve, a program walk) **once
/// per round** rather than once per candidate.
///
/// # Contract
/// `verify` MUST return exactly `n` verdicts. A shorter vector is read as
/// "unverified" past its end — fail-closed, never a spurious survivor. A
/// candidate already inactive stays inactive whatever `verify` says about it:
/// the set only shrinks, which is what guarantees termination.
///
/// `verify` SHOULD be monotone (a larger active set yields at least as many
/// survivors) for the result to be the unique greatest fixpoint; termination is
/// structural (the set strictly shrinks each non-final round) regardless.
pub fn refine_greatest_fixpoint_batch<F>(n: usize, mut verify: F) -> Vec<bool>
where
    F: FnMut(&[bool]) -> Vec<bool>,
{
    let mut active = vec![true; n];
    loop {
        let verdicts = verify(&active);
        let mut changed = false;
        let next: Vec<bool> = active
            .iter()
            .enumerate()
            .map(|(c, &was_active)| {
                // Absent verdict ⇒ unverified ⇒ dropped (fail-closed).
                let survives = was_active && verdicts.get(c).copied().unwrap_or(false);
                changed |= survives != was_active;
                survives
            })
            .collect();
        if !changed {
            return active;
        }
        active = next;
    }
}

/// Greatest-fixpoint refinement asking about **one candidate at a time**:
/// `survives(c, active)` decides candidate `c` against the current snapshot.
///
/// A thin adapter over [`refine_greatest_fixpoint_batch`] — each round maps the
/// predicate across `0..n` against one frozen `active`, so the two agree
/// exactly.
///
/// Prefer this form when the predicate is cheap and independent per
/// candidate; prefer the batch form when a round shares expensive work.
pub fn refine_greatest_fixpoint<F>(n: usize, mut survives: F) -> Vec<bool>
where
    F: FnMut(usize, &[bool]) -> bool,
{
    refine_greatest_fixpoint_batch(n, |active| (0..n).map(|c| survives(c, active)).collect())
}

#[cfg(test)]
mod tests {
    use crate::dataflow::grow_fixpoint;

    use super::*;

    #[test]
    fn test_refine_keeps_a_self_consistent_set_and_drops_a_broken_candidate() {
        // Three candidates. c0 and c1 mutually support each other (each survives
        // iff the other is active) — the exact circular shape a least fixpoint
        // cannot bootstrap but the greatest fixpoint keeps. c2 depends on an
        // always-failing condition, so it is dropped, and its removal must NOT
        // cascade into c0/c1 (they never depended on it).
        let deps: [&[usize]; 3] = [&[1], &[0], &[99]]; // 99 = out of range ⇒ never active
        let out = refine_greatest_fixpoint(3, |c, active| {
            deps[c]
                .iter()
                .all(|&d| active.get(d).copied().unwrap_or(false))
        });
        assert_eq!(
            out,
            vec![true, true, false],
            "mutual pair kept, broken dropped"
        );
    }

    #[test]
    fn test_refine_drops_an_entire_dependency_cascade() {
        // A chain c0→c1→c2 where c2's base condition fails: c2 falls, then c1
        // (needs c2), then c0 (needs c1) — the greatest fixpoint is empty.
        let deps: [&[usize]; 3] = [&[1], &[2], &[]];
        let base_ok = [true, true, false]; // c2's own guard is unsatisfiable
        let out = refine_greatest_fixpoint(3, |c, active| {
            base_ok[c] && deps[c].iter().all(|&d| active[d])
        });
        assert_eq!(
            out,
            vec![false, false, false],
            "the whole cascade collapses"
        );
    }

    /// Every system of needs over three members, each also refused on its own or not.
    #[test]
    fn test_shrink_fixpoint_over_every_three_member_system_matches_the_refinement() {
        const MEMBERS: usize = 3;
        const NEEDS: usize = MEMBERS * MEMBERS;
        for system in 0u32..1 << (NEEDS + MEMBERS) {
            let needs =
                |member: usize, other: usize| system & (1 << (member * MEMBERS + other)) != 0;
            let refused = |member: usize| system & (1 << (NEEDS + member)) != 0;

            let kept = shrink_fixpoint(&[2, 0, 1], |member: usize, standing| {
                let backed =
                    (0..MEMBERS).all(|other| !needs(member, other) || standing.contains(&other));
                !refused(member) && backed
            });
            let refined = refine_greatest_fixpoint(MEMBERS, |member, active| {
                let backed = (0..MEMBERS).all(|other| !needs(member, other) || active[other]);
                !refused(member) && backed
            });
            let expected = (0..MEMBERS).filter(|&member| refined[member]).collect();
            assert_eq!(kept, expected, "system={system:b}");
        }
    }

    /// The case that tells it from `grow_fixpoint`: a member that needs itself.
    #[test]
    fn test_shrink_fixpoint_keeps_a_member_that_rests_on_itself() {
        let on_itself = |member: u32, set: &HashSet<u32>| set.contains(&member);
        assert_eq!(shrink_fixpoint(&[7, 7], on_itself), HashSet::from([7]));
        assert!(grow_fixpoint(&[7], on_itself).is_empty());
    }

    /// A predicate that favours small sets still ends, on a set it confirms.
    #[test]
    fn test_shrink_fixpoint_ends_under_a_non_monotone_predicate() {
        let few = |_: u32, set: &HashSet<u32>| set.len() < 3;
        assert_eq!(shrink_fixpoint(&[1, 2, 3, 4], few).len(), 2);
        assert!(shrink_fixpoint(&[], few).is_empty());
    }

    /// A small deterministic PRNG — `Math::random` is unavailable and a fixed
    /// seed keeps the sweep reproducible build to build.
    fn xorshift(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    /// Random dependency graphs over `1..=6` candidates, as `deps[c]`.
    fn random_dep_graphs(count: usize) -> Vec<Vec<Vec<usize>>> {
        let mut seed: u64 = 0x9E3779B97F4A7C15;
        (0..count)
            .map(|_| {
                let n = (xorshift(&mut seed) % 6) as usize + 1;
                (0..n)
                    .map(|_| {
                        (0..n)
                            .filter(|_| xorshift(&mut seed).is_multiple_of(3))
                            .collect()
                    })
                    .collect()
            })
            .collect()
    }

    /// Independent oracle: the max-cardinality **closed** subset
    /// (`∀c ∈ S: deps[c] ⊆ S`), by enumerating all `2^n` subsets. Closed sets are
    /// union-closed, so the maximum-cardinality one is unique and IS the GFP.
    fn brute_force_gfp(deps: &[Vec<usize>]) -> Vec<bool> {
        let n = deps.len();
        let closed = |mask: u32| -> bool {
            (0..n).all(|c| (mask >> c) & 1 == 0 || deps[c].iter().all(|&d| (mask >> d) & 1 == 1))
        };
        let best = (0..(1u32 << n))
            .filter(|&m| closed(m))
            .max_by_key(|m| m.count_ones())
            .unwrap_or(0);
        (0..n).map(|c| (best >> c) & 1 == 1).collect()
    }

    #[test]
    fn test_refine_matches_a_brute_force_greatest_fixpoint() {
        for deps in random_dep_graphs(400) {
            let n = deps.len();
            let got = refine_greatest_fixpoint(n, |c, active| deps[c].iter().all(|&d| active[d]));
            assert_eq!(got, brute_force_gfp(&deps), "deps={deps:?}");
        }
    }

    #[test]
    fn test_batch_and_per_candidate_forms_agree_on_every_random_graph() {
        // The two entry points are one algebra: whatever the dependency shape,
        // asking candidate-by-candidate and asking for the whole verdict vector
        // must land on the same fixpoint. This is what lets a caller switch to
        // the batch form purely to amortise an expensive round.
        for deps in random_dep_graphs(400) {
            let n = deps.len();
            let one_at_a_time =
                refine_greatest_fixpoint(n, |c, active| deps[c].iter().all(|&d| active[d]));
            let batched = refine_greatest_fixpoint_batch(n, |active| {
                (0..n).map(|c| deps[c].iter().all(|&d| active[d])).collect()
            });
            assert_eq!(one_at_a_time, batched, "deps={deps:?}");
            assert_eq!(batched, brute_force_gfp(&deps), "deps={deps:?}");
        }
    }

    #[test]
    fn test_batch_round_sees_one_frozen_snapshot_and_costs_one_call_per_round() {
        // The whole point of the batch form: a round is ONE call, so a caller with
        // expensive shared setup pays it once per round rather than once per
        // candidate — the per-candidate form pays it again for every retest.
        let deps: [&[usize]; 3] = [&[1], &[2], &[]];
        let base_ok = [true, true, false];
        let mut rounds = 0;
        let out = refine_greatest_fixpoint_batch(3, |active| {
            rounds += 1;
            (0..3)
                .map(|c| base_ok[c] && deps[c].iter().all(|&d| active[d]))
                .collect()
        });
        assert_eq!(out, vec![false, false, false]);
        assert_eq!(rounds, 4, "one call per round, not one per candidate");
    }

    #[test]
    fn test_batch_treats_a_missing_verdict_as_unverified() {
        // Fail-closed: a `verify` returning fewer verdicts than candidates must
        // drop the unaddressed ones, never keep them. A kept-by-omission
        // candidate is an unproven fact trusted downstream.
        let out = refine_greatest_fixpoint_batch(4, |_| vec![true, true]);
        assert_eq!(out, vec![true, true, false, false]);
    }

    #[test]
    fn test_refine_all_survive_is_the_full_set() {
        assert_eq!(
            refine_greatest_fixpoint(4, |_, _| true),
            vec![true; 4],
            "a predicate that never rejects keeps all"
        );
        assert_eq!(
            refine_greatest_fixpoint_batch(4, |_| vec![true; 4]),
            vec![true; 4]
        );
    }

    #[test]
    fn test_refine_of_zero_candidates_is_empty() {
        assert!(refine_greatest_fixpoint(0, |_, _| true).is_empty());
        assert!(refine_greatest_fixpoint_batch(0, |_| Vec::new()).is_empty());
    }

    #[test]
    fn test_a_reactivated_candidate_stays_dropped() {
        // The active set only ever shrinks. A `verify` that flips a dropped
        // candidate back to `true` must not resurrect it — otherwise the
        // iteration could oscillate and never terminate.
        let mut round = 0;
        let out = refine_greatest_fixpoint_batch(2, |_| {
            round += 1;
            // Round 1 drops c0; every later round claims it survives again.
            if round == 1 {
                vec![false, true]
            } else {
                vec![true, true]
            }
        });
        assert_eq!(out, vec![false, true], "a dropped candidate never returns");
    }

    #[test]
    fn test_batch_verdicts_past_the_candidate_count_are_ignored() {
        let out = refine_greatest_fixpoint_batch(2, |_| vec![true, true, true, true]);
        assert_eq!(out, vec![true, true]);
    }

    #[test]
    fn test_refine_result_is_unchanged_by_one_more_round_on_every_random_graph() {
        for deps in random_dep_graphs(400) {
            let n = deps.len();
            let verify = |active: &[bool]| -> Vec<bool> {
                (0..n).map(|c| deps[c].iter().all(|&d| active[d])).collect()
            };
            let fixed = refine_greatest_fixpoint_batch(n, &verify);
            assert_eq!(
                verify(fixed.as_slice()),
                fixed,
                "not a fixpoint: deps={deps:?}"
            );
        }
    }

    #[test]
    fn test_refine_a_self_supporting_candidate_survives_and_a_failing_base_does_not() {
        let deps: [&[usize]; 2] = [&[0], &[0]];
        let base_ok = [true, false];
        let out = refine_greatest_fixpoint(2, |c, active| {
            base_ok[c] && deps[c].iter().all(|&d| active[d])
        });
        assert_eq!(out, vec![true, false]);
    }

    #[test]
    fn test_refine_a_set_nothing_removes_is_decided_in_exactly_one_round() {
        let mut calls = 0;
        let out = refine_greatest_fixpoint(3, |_, _| {
            calls += 1;
            true
        });
        assert_eq!(out, vec![true; 3]);
        assert_eq!(calls, 3, "one predicate call per candidate, in one round");
    }
}
