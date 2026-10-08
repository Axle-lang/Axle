//! What a solve may spend, and what may be believed of its outcome.
//!
//! The budget is the caller's domain knowledge turned into a proof: a lattice
//! height bounds how many times one node can strictly ascend, so a solve that
//! exceeds it has not merely run long — it has broken an assumption. [`Solved`]
//! carries that distinction into the result: a capped or non-monotone solve
//! hands back no state at all, because a value returned behind an ignorable
//! flag is a value that gets read anyway.

use crate::error::KernelError;

/// What a solve is allowed to spend, and when widening starts.
pub struct FixpointSpec {
    /// The height of the per-node lattice — the number of times one node's
    /// state can strictly ascend. It is the caller's domain knowledge, and it is
    /// what turns the budget below into a proof rather than a hope.
    pub lattice_height: u32,
    /// A latency ceiling, independent of correctness. `None` uses the
    /// theoretical bound. Exceeding it yields [`Solved::Capped`] — a refusal,
    /// never a result.
    pub latency_cap: Option<u32>,
    /// Re-evaluations of a node before widening starts loosening its state.
    /// [`crate::error::defaults::WIDEN_DELAY`] is the recommended value.
    pub widen_delay: u32,
}

impl FixpointSpec {
    /// Node re-evaluations this solve may perform: `nodes · (height + 1) + 1`,
    /// lowered to [`latency_cap`](Self::latency_cap) when one is set.
    ///
    /// Saturating throughout — a graph large enough to overflow the count is a
    /// graph whose solve would be capped long before, and the cap is the
    /// conservative direction (it refuses, it does not truncate silently).
    pub fn budget(&self, node_count: usize) -> u32 {
        let per_node = u64::from(self.lattice_height).saturating_add(1);
        let total = (node_count as u64)
            .saturating_mul(per_node)
            .saturating_add(1);
        let theoretical = u32::try_from(total).unwrap_or(u32::MAX);
        match self.latency_cap {
            Some(cap) => theoretical.min(cap),
            None => theoretical,
        }
    }
}

/// The outcome of a solve, and what may be believed of it.
#[derive(Debug, PartialEq, Eq)]
pub enum Solved<S> {
    /// A fixpoint: every node was recomputed and none changed.
    Converged {
        /// The fixpoint state.
        state: S,
        /// Node re-evaluations performed.
        rounds: u32,
    },
    /// The budget ran out. The state is a truncated ascent; a must-analysis
    /// discards it.
    Capped {
        /// The state as of the last re-evaluation performed.
        state: S,
        /// Node re-evaluations performed.
        rounds: u32,
        /// Node re-evaluations allowed.
        budget: u32,
    },
    /// A node's state descended the lattice.
    NonMonotone {
        /// The node whose state descended.
        node: usize,
        /// The re-evaluation count at which it was observed.
        round: u32,
    },
}

impl<S> Solved<S> {
    /// The state, and only when it may be believed.
    ///
    /// A capped or non-monotone solve yields `None`: the value exists, but no
    /// analysis is entitled to read it, and returning it behind an ignorable
    /// flag is how it gets read anyway.
    pub fn trusted(self) -> Option<S> {
        match self {
            Solved::Converged { state, .. } => Some(state),
            Solved::Capped { .. } | Solved::NonMonotone { .. } => None,
        }
    }

    /// The state, or the refusal that explains why there is none — the shape a
    /// caller propagating with `?` wants.
    pub fn require(self) -> Result<S, KernelError> {
        match self {
            Solved::Converged { state, .. } => Ok(state),
            Solved::Capped { rounds, budget, .. } => {
                Err(KernelError::NotConverged { rounds, budget })
            }
            Solved::NonMonotone { node, round } => Err(KernelError::NonMonotone { node, round }),
        }
    }

    /// Node re-evaluations performed.
    pub fn rounds(&self) -> u32 {
        match self {
            Solved::Converged { rounds, .. } | Solved::Capped { rounds, .. } => *rounds,
            Solved::NonMonotone { round, .. } => *round,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spec at the recommended widening delay, so a test that is not about
    /// the delay does not accidentally exercise it.
    fn spec(lattice_height: u32, latency_cap: Option<u32>) -> FixpointSpec {
        FixpointSpec {
            lattice_height,
            latency_cap,
            widen_delay: crate::error::defaults::WIDEN_DELAY,
        }
    }

    /// The bound is a proof, not a margin: exactly `nodes · (height + 1) + 1`,
    /// which is one re-evaluation past the `height + 1` states a node can hold —
    /// the final one that changes nothing and ends the solve.
    #[test]
    fn test_budget_is_one_past_the_ascents_a_monotone_solve_can_spend() {
        assert_eq!(spec(3, None).budget(1), 5);
        assert_eq!(spec(0, None).budget(4), 5);
        assert_eq!(spec(7, None).budget(100), 801);
    }

    /// An empty graph still gets its one re-evaluation, so a budget of zero
    /// never comes from the arithmetic — only from an explicit cap.
    #[test]
    fn test_budget_over_an_empty_graph_is_one_not_zero() {
        assert_eq!(spec(5, None).budget(0), 1);
    }

    /// A graph large enough to overflow the count saturates to `u32::MAX`
    /// rather than wrapping, and `u32::MAX` is the conservative direction: the
    /// solve is refused at the cap, never truncated into a wrong state.
    #[test]
    fn test_budget_saturates_rather_than_wrapping_on_a_huge_graph() {
        assert_eq!(spec(u32::MAX, None).budget(usize::MAX), u32::MAX);
        assert_eq!(spec(u32::MAX, None).budget(usize::MAX / 2), u32::MAX);
    }

    /// The theoretical bound is lowered to the cap when the cap is smaller —
    /// that is the whole of what a latency cap is for.
    #[test]
    fn test_latency_cap_lowers_the_budget_when_it_is_the_smaller_of_the_two() {
        assert_eq!(spec(100, Some(10)).budget(100), 10);
    }

    /// A cap larger than the bound changes nothing: past the bound, extra
    /// re-evaluations would only let a broken invariant run longer.
    #[test]
    fn test_latency_cap_above_the_bound_does_not_raise_it() {
        assert_eq!(spec(3, Some(u32::MAX)).budget(1), 5);
    }

    /// A cap of zero is a refusal to spend anything, and it must reach the
    /// solve as `0` — not as the theoretical bound — so the first re-evaluation
    /// is already `Capped`.
    #[test]
    fn test_latency_cap_of_zero_admits_no_re_evaluation() {
        assert_eq!(spec(3, Some(0)).budget(1000), 0);
    }

    // `trusted` and `require` both consume the outcome, so each assertion is
    // handed its own: a builder rather than a shared binding.
    fn converged() -> Solved<i32> {
        Solved::Converged {
            state: 5,
            rounds: 3,
        }
    }

    fn capped() -> Solved<i32> {
        Solved::Capped {
            state: 5,
            rounds: 9,
            budget: 9,
        }
    }

    /// A converged solve is the one outcome whose state may be read.
    #[test]
    fn test_converged_state_is_trusted() {
        assert_eq!(converged().trusted(), Some(5));
        assert_eq!(converged().require(), Ok(5));
        assert_eq!(converged().rounds(), 3);
    }

    /// A capped solve holds a state and no analysis is entitled to read it:
    /// returning it behind an ignorable flag is how a truncated ascent becomes
    /// a fact the program does not support.
    #[test]
    fn test_capped_state_is_refused_by_both_doors() {
        assert_eq!(capped().trusted(), None);
        assert_eq!(
            capped().require(),
            Err(KernelError::NotConverged {
                rounds: 9,
                budget: 9
            })
        );
        assert_eq!(capped().rounds(), 9);
    }

    /// A descent is its own refusal, reported apart from the cap: the fix for a
    /// caller invariant broken is a different one from a budget set too low.
    #[test]
    fn test_non_monotone_state_is_refused_and_names_the_node() {
        let non_monotone = || Solved::<i32>::NonMonotone { node: 2, round: 5 };
        assert_eq!(non_monotone().trusted(), None);
        assert_eq!(
            non_monotone().require(),
            Err(KernelError::NonMonotone { node: 2, round: 5 })
        );
        assert_eq!(non_monotone().rounds(), 5);
    }
}
