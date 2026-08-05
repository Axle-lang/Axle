//! Semantic construction kernel — Layer 0 (L0 KERNEL).
//!
//! The low-level, language-agnostic **mechanism** on which `axle_sema`
//! builds. It owns the machinery a semantic phase repeats — driving an
//! ordered list of passes, and solving a monotone fixpoint — while the
//! *policy* (which passes, which order, what a lattice means) stays in
//! the consumer. It references neither the HIR, the AST, nor any Axle
//! type: everything here is parameterised over the caller's own types.
//!
//! Modules:
//! - [`pass`] — the pass scheduler ([`pass::Schedule`]): declared order,
//!   per-pass timing, gating, a post-run hook, and an order-validity
//!   check.
//! - [`dataflow`] — the monotone fixpoint engines and the lattice
//!   interface they compose with: [`dataflow::grow_fixpoint`] /
//!   [`dataflow::propagate`] drive a growing set of node ids to its least
//!   fixpoint, [`dataflow::nodes_on_cycle`] reports which nodes lie on a
//!   directed cycle, [`dataflow::iterate_to_fixpoint`] folds an arbitrary
//!   lattice state to convergence under a caller step + hard iteration cap,
//!   [`dataflow::forward_dataflow_widened`] solves a per-node state over a
//!   CFG with delayed widening (terminating by construction), and
//!   [`dataflow::lattice`] holds the [`Lattice`] trait, [`MapLattice`] and
//!   [`Lifted`] (the ⊥-lift that models reachability) the solvers are
//!   generic over.
//!
//!   Two of the engines run the fixpoint *downward* instead, for facts a
//!   least fixpoint from "nothing proven" can never bootstrap because they
//!   are mutually inductive with no base case: [`dataflow::gfp`] refines a
//!   candidate set to its largest self-consistent subset, and
//!   [`dataflow::loop_invariant`] applies the same guess-and-verify around a
//!   loop (assume at the header, verify at the back edge).
//! - [`graph`] — the control-flow graph structures a flow-sensitive
//!   analysis runs over: [`graph::cfg::CfgGraph`] (the predecessor
//!   accumulator), [`graph::structured::StructuredCfg`] (the loop-frame /
//!   `break`-`continue` / exit discipline of lowering structured source into
//!   it) and [`graph::dominators`] (the immediate-dominator tree derived
//!   from it).
//! - [`interval`] — the integer interval abstract domain
//!   ([`interval::Interval`]): the `[lo, hi]` lattice (join / meet / widening)
//!   and the monotone integer-arithmetic transfer functions a range analysis
//!   rides on top of the [`dataflow`] fixpoint. Pure algebra, no Axle type.
//! - [`scope`] — the lexically-scoped shadowing key→value stack
//!   ([`scope::ScopeStack`]): the frame-stack discipline (push/pop a
//!   nested scope, inner bindings shadow outer, clear-across-all-frames on
//!   invalidation) a flow-sensitive walker repeats for every scoped fact.
//!
//! `axle_sema` supplies the concrete passes and lattices; this crate
//! supplies the loop, the timing, and the convergence.

#![forbid(unsafe_code)]

pub mod dataflow;
pub mod graph;
pub mod interval;
pub mod pass;
pub mod relational;
pub mod scope;

pub use dataflow::lattice::{Lattice, MapLattice};
