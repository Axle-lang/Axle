//! Fixpoint by worklist, with a **proved** termination bound and an outcome
//! that says what may be believed.
//!
//! # Role
//!
//! A round-based solver recomputes every node each round, whether or not
//! anything reaching it moved. A worklist recomputes only the nodes a change
//! actually reached, which is the same fixpoint at a fraction of the transfers.
//! That is the cheap half of what this module is for. The load-bearing half is
//! the outcome type.
//!
//! # Three outcomes, because they mean three different things
//!
//! A round-capped solver reports one bit: did it converge. That bit conflates
//! two failures a caller must treat oppositely, and hides a third entirely:
//!
//! - [`Solved::Converged`] — every node was recomputed without changing. The
//!   state is a fixpoint and may be read.
//! - [`Solved::Capped`] — the budget ran out first. The state is a **truncated
//!   ascent**, not an over-approximation of anything: the nodes still on the
//!   worklist hold values their predecessors have already outgrown. A
//!   must-analysis that reads it proves facts the program does not support.
//!   Cut short, [`descend_worklist`] is no better: what it holds is still assumed.
//! - [`Solved::NonMonotone`] — a transfer moved a node's state *down* the
//!   lattice. Termination here rests on every rewrite ascending, so a descent is
//!   not "slow convergence"; it is a caller invariant broken, and it is a
//!   separate variant because the fix is a different one.
//!
//! [`Solved::trusted`] hands the state back only for the first, so a caller
//! cannot consume a truncated one by forgetting to test a flag.
//!
//! # The budget is a fact, not a setting
//!
//! A monotone state over a lattice of height `h` can ascend at most `h` times
//! per node, and each ascent queues at most one entry per outgoing edge, so
//! `nodes + h · edges + 1` re-evaluations is a bound, not a guess
//! ([`FixpointSpec::budget`]). A caller may lower it with
//! [`FixpointSpec::latency_cap`] to bound latency, and lowering it turns a slow
//! solve into [`Solved::Capped`] — never into a wrong answer.
//!
//! # The ascent check runs in every build profile
//!
//! `prev ⊑ next` is verified at each rewrite in debug **and** release: it is
//! what makes the budget a bound, so a build where it is absent is a build where
//! the bound is unproven. Only the stronger pairwise probe — that a larger
//! in-state yields a larger transfer output, over the pairs actually observed —
//! is `debug_assertions`-only, because it costs a retained state per node.
//! [`Solved::NonMonotone`] is therefore observable in release, through the
//! ascent check, and never masquerades as [`Solved::Capped`].
//!
//! Language-agnostic (L0, R-09): the state is a caller [`Lattice`], the graph is
//! a [`BuiltCfg`] of bare indices, the transfers are closures.

mod descend;
mod forward;
pub mod sets;
mod spec;

pub use descend::descend_worklist;
pub use forward::{arriving_at, solve_forward, ForwardPlan};
pub use sets::{propagate_bounded, propagate_joined, ExpansionCap, Unsettled};
pub use spec::{FixpointSpec, GraphSize, Solved};

// `tests` reaches these through `use super::*`, and the solve they exercise is
// assembled from all three: a lattice state over a built graph, refused with a
// kernel error.
#[cfg(test)]
use crate::dataflow::lattice::Lattice;
#[cfg(test)]
use crate::error::KernelError;
#[cfg(test)]
use crate::graph::build::BuiltCfg;

#[cfg(test)]
mod tests;
