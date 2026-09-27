//! Layer: L0 — Kernel — language-agnostic mechanism.
//! Depends on: axle_common (L1).
//!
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
//! - [`annotation`] — the annotation engine: a [`annotation::Registry`] of
//!   [`annotation::Spec`]s (name, admitted sites, value shape) and
//!   [`annotation::resolve`], which holds the annotations written on one site
//!   to their specs in one walk and returns both the values the site states
//!   and the typed [`annotation::Refusal`]s — so a checker and a reader cannot
//!   disagree about which annotation counted. Sites and positions are the
//!   caller's types.
//! - [`pass`] — the pass driver [`pass::Pipeline`], over the ordering walk
//!   [`pass::check_order`] (`requires`, `provides`, `forbids`, plus the two
//!   rules stated over [`pass::PassTier`]: an optional pass never precedes a
//!   verifier, and nothing mandatory requires an optional pass). It carries
//!   declared order, per-pass timing, gating on the context *and the sink so
//!   far*, a post-run hook, and an observer — and it is the one that
//!   invalidates: a pass declares what it destroys through
//!   [`pass::ScheduledPass`] and reports a [`pass::Changed`], the driver
//!   applies the caller's [`pass::ApplyInvalidation`] after every rewrite, and
//!   repeats to a fixpoint under a budget. The declaration is a required trait
//!   method, so a fact derived from a shape a pass rewrote cannot outlive the
//!   rewrite by omission.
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
//!   it), [`graph::build::StructuredBuilder`] (the descent driver above both:
//!   the caller names the shape of a construct, never a node id, so
//!   [`graph::build::BuiltCfg`] guarantees every predecessor is in range) and
//!   [`graph::dominance`] (the dominance oracle — the immediate-dominator tree,
//!   the dominance frontier, the post-dominance dual, and the natural loops).
//! - [`error`] — [`error::KernelError`], the one refusal every engine returns
//!   so a caller composing several of them propagates with `?`, plus the
//!   message table and the recommended numeric defaults.
//! - [`interval`] — the integer interval abstract domain
//!   ([`interval::Interval`]): the `[lo, hi]` lattice (join / meet / widening)
//!   and the monotone integer-arithmetic transfer functions a range analysis
//!   rides on top of the [`dataflow`] fixpoint. Pure algebra, no Axle type.
//! - [`relational`] — the difference-bound domain
//!   ([`relational::Dbc`]): sparse constraints `hi − lo ≤ c` over opaque keys
//!   with a hop-capped transitive query ([`relational::query_diff`] for the
//!   number the graph gives, [`relational::query_diff_bound`] for the same
//!   answer as a *proof* — one that tells an unsatisfiable store apart from a
//!   very tight one — and [`relational::relax_from`] for a whole row at once),
//!   the between-variables layer the per-value [`interval`] domain cannot
//!   express. Beside it live the zone transfers that move a state along a
//!   program (`tighten` / `forget_keys` / `eliminate_key` / `shifted_edges` /
//!   `lower_edges` / `pin_pairs`), the interprocedural
//!   summarize / rename / instantiate trio, and
//!   [`relational::KeyIntern`] — the term → opaque-key table with a reserved
//!   sentinel, a hard cap, and deterministic iteration.
//! - [`bounds`] — the proof obligation an indexed access poses,
//!   `0 ≤ index < bound` ([`bounds::Obligation`]), discharged
//!   ([`bounds::discharge`], or [`bounds::verdict`] for the two halves apart)
//!   from the [`interval`] and [`relational`] stores **together** over one
//!   shared key space. Each half is decided by the same internal primitive — the
//!   minimum of what the two stores say about `hi − lo` — so a term bounded
//!   above by one and below by the other is bounded here, which neither domain
//!   can conclude alone. Beside it, [`bounds::FactStore`] is what *fills* the
//!   interval half — several sources deposit, the store intersects — so
//!   [`bounds::is_nonneg`] is a lookup over one arithmetic instead of a proof
//!   each consumer re-derives.
//! - [`induction`] — the induction algebra: canonical polynomials over opaque
//!   keys ([`induction::Poly`]), the affine recurrence an index follows across
//!   a loop nest ([`induction::Recurrence`]), and the span a group of such
//!   indices covers, with the wrap argument that lets one precheck stand for a
//!   guard on every access ([`induction::wrap_exact_limit`]).
//! - [`provenance`] — [`provenance::Why`] and [`provenance::Proven`], the
//!   justification an engine reports beside its answer, so a caller can tell an
//!   exhausted hop budget from a fact nothing bounds from a store that
//!   contradicts itself — three refusals a bare `false` collapses into one.
//! - [`ownership`] — the exactly-once release discipline:
//!   [`ownership::Backings`] collapses every name that reaches one piece of
//!   storage onto a single [`ownership::BackingId`], and
//!   [`ownership::ReleaseLedger`] files at most one release against each,
//!   carrying the plan its allocation determined. A second filing is
//!   **refused** ([`ownership::Claim::Held`]) rather than created, and storage
//!   released outside the ledger is withheld from filing whichever order the
//!   two facts are discovered in — so a double free stops being a defect a
//!   producer must remember to avoid and becomes a state the structure cannot
//!   hold.
//! - [`scope`] — the lexically-scoped shadowing key→value stack
//!   ([`scope::ScopeStack`]): the frame-stack discipline (push/pop a
//!   nested scope, inner bindings shadow outer, clear-across-all-frames on
//!   invalidation) a flow-sensitive walker repeats for every scoped fact.
//!
//! `axle_sema` supplies the concrete passes and lattices; this crate
//! supplies the loop, the timing, and the convergence.

#![forbid(unsafe_code)]

pub mod annotation;
pub mod bounds;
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
