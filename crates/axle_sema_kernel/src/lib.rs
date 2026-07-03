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
//! - [`dataflow`] — the monotone fixpoint engine: [`dataflow::grow_fixpoint`]
//!   drives a growing set of node ids to its least fixpoint under a
//!   caller-supplied monotone predicate.
//!
//! `axle_sema` supplies the concrete passes and lattices; this crate
//! supplies the loop, the timing, and the convergence.

#![forbid(unsafe_code)]

pub mod dataflow;
pub mod pass;
