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
