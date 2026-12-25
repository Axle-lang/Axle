//! Solving one unit, and reading back what the solve decided.
//!
//! [`units`] decides which bodies are units and what each may assume at entry
//! (both **cost** decisions, never soundness), and [`harvest`] what is read off them;
//! [`flow`] is the forward must-engine
//! — transfer, intersection meet, loop-header widening; [`merge`] is the pinned
//! merge the solve and its reader share; [`nonneg`] proves the
//! lower bound the upper bound needs ([`guarded_steps`] names the increments its
//! counters may take on a loop header's word); [`read_solved`] is the single reader of the
//! converged state, with [`bridged_access`] for the slot a call stands for and
//! [`interface_facts`] for what it hands its callee; [`width_stamp`] projects the
//! width witness onto the narrowing
//! casts it justifies.

pub(crate) mod bridged_access;
pub(crate) mod call_site_verdicts;
pub(crate) mod flow;
mod guarded_steps;
pub(crate) mod harvest;
mod interface_facts;
pub(crate) mod merge;
pub(crate) mod nonneg;
pub(crate) mod read_solved;
pub(crate) mod units;
pub(crate) mod width_stamp;
