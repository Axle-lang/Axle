//! Forward dataflow over an explicit control-flow graph — the flow-sensitive
//! solver a sema analysis rides instead of hand-rolling its own forward walk,
//! branch join and loop fixpoint.
//!
//! [`widened`] is the solver; [`arrival`] is what a node receives: the merge of its
//! predecessors, and the split of a loop header's edges into entry and back.
//!
//! Language-agnostic (L0, R-09): the CFG is predecessor lists of bare `usize`,
//! the state is a caller generic, and the meet / widen / transfer are closures.

mod arrival;
mod widened;

pub use arrival::{back_edge_targets, in_state, in_state_from, meet_all, EdgeKind};
pub use widened::{forward_dataflow_widened, WidenedSolve};
