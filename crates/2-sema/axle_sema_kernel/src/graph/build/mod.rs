//! The structured-descent driver: the caller describes the **shape** of a
//! construct, the kernel wires the graph and hands back the frontier that
//! follows.
//!
//! # Role
//!
//! [`crate::graph::cfg::CfgGraph`] owns the edges and
//! [`crate::graph::structured::StructuredCfg`] owns the loop-frame and exit
//! bookkeeping. What sits above both — the frontier discipline, and the
//! `if` / `while` wiring that turns a source construct into nodes and edges —
//! is what a lowering actually rewrites each time it is re-derived, and it is
//! what lives here. A caller supplies a payload type and a shape per construct;
//! it never supplies a node number.
//!
//! # The invariant this exists for
//!
//! **Every id in the finished graph is minted here and never received from the
//! caller.** A predecessor is an index into the predecessor lists themselves,
//! and the engines built on them dereference it directly; an id a caller
//! computed is an id a caller can compute wrongly. Routing every construct
//! through this driver removes the parameter through which that mistake enters,
//! so [`BuiltCfg`]'s in-range guarantee is structural rather than checked.
//!
//! Three further properties follow from the same source:
//!
//! - **No node is minted from unreachable code** ([`Frontier::dead`]), so an
//!   empty predecessor list means the function entry and nothing else.
//! - **A `break` reaches the exit join without passing the guard-false node**,
//!   the soundness shape [`crate::graph::structured`] documents: leaving a loop
//!   with the guard still true must not inherit the assumption that it is
//!   false.
//! - **A failure to wire is returned, never absorbed.** A dropped edge removes
//!   a merge, and for a must-analysis fewer merges give a *more precise* state —
//!   that is, more facts "proven". The sharp case is a lost latch: the loop
//!   reads as straight-line code, nothing widens at the header, and a bound that
//!   breaks on the second iteration is taken as holding on every one. The caller
//!   that receives the error bails the function, which keeps every check.
//!
//! # A loop is not a [`Shape`]
//!
//! Every other construct is wired in one call, because the caller has nothing
//! to build in the middle of it. A loop does: its body is built *between* the
//! header and the latch, and the body's jumps need the frame open while they
//! are walked. So a loop is [`open_loop`](StructuredBuilder::open_loop) /
//! [`close_loop_with`](StructuredBuilder::close_loop_with), and the handle the
//! first returns carries the nesting depth the second checks — pairing the two
//! becomes a refusal rather than a discipline.
//!
//! Language-agnostic (L0, R-09): node ids are bare `usize`, the payload `N` is a
//! caller generic, and nothing here learns what a node contains.

pub mod builder;
pub mod built;
pub mod frontier;
pub mod shape;

pub use builder::{ExitRecording, StructuredBuilder};
pub use built::BuiltCfg;
pub use frontier::Frontier;
pub use shape::{BranchArms, Jump, LoopHandle, LoopOpening, LoopPlan, Shape, Step};

#[cfg(test)]
mod tests;
