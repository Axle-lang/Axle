//! Layer: L0 — Kernel — language-agnostic mechanism.
//! Depends on: axle_common (L1).
//!
//! Semantic construction kernel — Layer 0 (L0 KERNEL).
//!
//! The low-level, language-agnostic **mechanism** on which `axle_sema` builds.
//! It owns the machinery a semantic phase repeats — driving an ordered list of
//! passes, and solving a monotone fixpoint — while the *policy* (which passes,
//! which order, what a lattice means) stays in the consumer. It references
//! neither the HIR, the AST, nor any Axle type: everything here is parameterised
//! over the caller's own types. `axle_sema` supplies the concrete passes and
//! lattices; this crate supplies the loop, the timing, and the convergence.
//!
//! Modules:
//! - [`annotation`] — the annotation engine: a [`annotation::Registry`] of
//!   [`annotation::Spec`]s and [`annotation::resolve`], which holds the
//!   annotations written on one site to their specs in one walk and returns both
//!   the values the site states and the typed [`annotation::Refusal`]s — so a
//!   checker and a reader cannot disagree about which annotation counted.
//! - [`pass`] — the pass driver [`pass::Pipeline`] over the ordering walk
//!   [`pass::check_order`] (`requires`, `provides`, `forbids`, plus the two
//!   [`pass::PassTier`] rules: an optional pass never precedes a verifier, and
//!   nothing mandatory requires an optional pass) — declared order, timing,
//!   gating, and one pass over the table that applies the caller's invalidation
//!   after every row that reports a change.
//! - [`dataflow`] — the monotone fixpoint engines and the [`Lattice`] interface
//!   they compose with: [`dataflow::grow_fixpoint`] / [`dataflow::propagate`]
//!   drive a growing set of node ids to its least fixpoint,
//!   [`dataflow::iterate_to_fixpoint`] folds an arbitrary lattice state to
//!   convergence, [`dataflow::forward_dataflow_widened`] solves a per-node state
//!   over a CFG with delayed widening, and two engines run *downward* for
//!   mutually inductive facts a least fixpoint cannot bootstrap
//!   ([`dataflow::gfp`], [`dataflow::loop_invariant`]).
//! - [`graph`] — the CFG structures a flow-sensitive analysis runs over:
//!   [`graph::cfg::CfgGraph`], [`graph::structured::StructuredCfg`] (the loop
//!   frame / `break`-`continue` discipline), [`graph::build::StructuredBuilder`]
//!   (the caller names a construct's shape, never a node id, so every
//!   predecessor is in range) and [`graph::dominance`] (idom tree, frontier).
//! - [`error`] — [`error::KernelError`], the one refusal every engine returns so
//!   a caller composing several propagates with `?`, plus the message table and
//!   the recommended numeric defaults.
//! - [`interval`] — the integer interval abstract domain
//!   ([`interval::Interval`]): the `[lo, hi]` lattice (join / meet / widening)
//!   and the monotone integer-arithmetic transfers a range analysis rides on top
//!   of the [`dataflow`] fixpoint. Pure algebra, no Axle type.
//! - [`relational`] — the difference-bound domain ([`relational::Dbc`]): sparse
//!   constraints `hi − lo ≤ c` over opaque keys with a hop-capped transitive
//!   query, the between-variables layer the per-value [`interval`] domain cannot
//!   express. Beside it live the zone transfers, the summarize / rename /
//!   instantiate trio, and [`relational::KeyIntern`] (the term → key table with
//!   a reserved sentinel, a hard cap and deterministic iteration).
//! - [`bounds`] — the proof obligation an indexed access poses,
//!   `0 ≤ index < bound` ([`bounds::Obligation`]), discharged from the
//!   [`interval`] and [`relational`] stores **together** over one shared key
//!   space: each half is the minimum of what the two stores say about `hi − lo`,
//!   so a term bounded by one above and the other below is bounded here.
//! - [`induction`] — the induction algebra: canonical polynomials over opaque
//!   keys ([`induction::Poly`]), the affine recurrence an index follows across a
//!   loop nest ([`induction::Recurrence`]), and the span a group of such indices
//!   covers, with the wrap argument that lets one precheck stand for a guard on
//!   every access ([`induction::wrap_exact_limit`]).
//! - [`provenance`] — [`provenance::Why`] / [`provenance::Proven`], the
//!   justification an engine reports beside its answer, so a caller can tell an
//!   exhausted hop budget from a fact nothing bounds from a self-contradicting
//!   store — three refusals a bare `false` collapses into one.
//! - [`ownership`] — the exactly-once release discipline:
//!   [`ownership::Backings`] collapses every name reaching one piece of storage
//!   onto a single [`ownership::BackingId`], and [`ownership::ReleaseLedger`]
//!   files at most one release against each, carrying the plan its allocation
//!   determined. A second filing is **refused** ([`ownership::Claim::Held`]), so
//!   a double free stops being a defect a producer must remember to avoid and
//!   becomes a state the structure cannot hold. [`ownership::Reach`] holds
//!   which names a value read through a name may point into. Beside them,
//!   [`ownership::ExitFrames`] holds the blocks, loops and handlers a walk is
//!   inside and answers which entries each way out runs, so no exit is served
//!   from a slice the consumer computed itself.
//! - [`arith_fit`] — the window obligation: does a value, or the result of
//!   `+ − × neg`, stay inside the window its type gives it
//!   ([`arith_fit::Window`], [`arith_fit::FitVerdict`]).
//! - [`claim`] — the first-claimant table ([`claim::ClaimTable`]): one key, one
//!   holder, and every later claim learns who was first
//!   ([`claim::ClaimOutcome`]) instead of the producer rescanning its rows.
//! - [`scope`] — the lexically-scoped shadowing key→value stack
//!   ([`scope::ScopeStack`]): the frame-stack discipline (push/pop a nested
//!   scope, inner bindings shadow outer, clear-across-all-frames on
//!   invalidation) a flow-sensitive walker repeats for every scoped fact.

#![forbid(unsafe_code)]

pub mod annotation;
pub mod arith_fit;
pub mod bounds;
pub mod claim;
pub mod dataflow;
pub mod error;
pub mod graph;
pub mod induction;
pub mod interval;
pub mod ownership;
pub mod pass;
pub mod provenance;
pub mod relational;
pub mod scope;

pub use dataflow::lattice::{Lattice, MapLattice};
pub use error::KernelError;
