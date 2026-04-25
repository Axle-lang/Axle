//! Flow-sensitive ownership tracker — **skeleton** for vague 4 of the
//! rearchitecture (`AXLE_REARCHITECTURE.md` §3.7 / F-18).
//!
//! ## What this will check, once finished
//!
//! Each binding (local or `own<T>` parameter) follows a lattice:
//!
//! ```text
//!                   Live
//!                    │
//!        ┌───────────┼───────────┐
//!        │           │           │
//!     LiveOwned   LiveBorrow  LiveShared
//!        │           │           │
//!        └───────────┼───────────┘
//!                    │
//!                 Consumed         (own<T> passed / moved)
//!                    │
//!                 Dropped          (out-of-scope or explicit free())
//!
//!                 MaybeConsumed    (meet of two branches that disagree)
//! ```
//!
//! Diagnostics (vague-4 catalog, AXLE_REARCHITECTURE.md §5.4):
//!
//! - **E0501** — `own<T>` consumed multiple times. Refines [`super::consume`]
//!   by being control-flow-aware.
//! - **E0504** — `own<T>` argument from a `Borrowed` binding (the caller
//!   only borrowed, can't transfer).
//! - **E0505** — Conditional consume (one branch consumes, another reads
//!   afterwards).
//! - **E0506** — Use after free (read after `Dropped`).
//! - **E0507** — Free in unreachable branch.
//! - **E0508** — Refcount imbalance (retain without matching release).
//!
//! ## Why not wired yet
//!
//! Implementing the lattice + meet at every CFG join + consume
//! transitions per call site introduces a high false-positive risk on
//! existing Axle samples. The rearchitecture plan deliberately phases
//! this in behind a feature flag (`--experimental-ownership`) once the
//! samples cover every shape. Today this file holds the API skeleton
//! so call sites can already reference `flow::check_function` without
//! the implementation churning. [`super::check`] does not call it.
//!
//! ## Sketch
//!
//! ```text
//! pub fn check_function(
//!     program: &HirProgram,    // for callee param ownership lookups
//!     f: &HirFunction,
//!     errors: &mut Vec<Diagnostic>,
//! ) {
//!     let mut state = State::default();
//!     seed_params(&f.params, &mut state);   // own → LiveOwned, etc.
//!     walk_block(program, f, &f.body, state, errors);
//! }
//! ```
//!
//! Where `walk_block` is a depth-first walker that:
//! - reads → asserts `state[binding].is_readable()`,
//! - calls → applies `Consumed` to args matching `own<T>` callee params,
//! - if/match/switch → walks each branch then `state.meet(other)`,
//! - free → transitions to `Dropped`.
//!
//! See AXLE_PROTOTYPE_CODE.md §9 for a fuller implementation outline
//! (`crates/axle_sema/src/check/ownership/flow.rs` in the prototype tree).

use crate::error::SemanticError;
use axle_hir::{HirFunction, HirProgram};

/// Run the flow-sensitive ownership tracker on a single function.
///
/// **No-op until vague 4 wires the implementation.** The signature is
/// stable so [`super::check`] can call it without a churn-inducing
/// API change later.
#[allow(unused_variables, dead_code, clippy::ptr_arg)]
pub fn check_function(
    program: &HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // Intentionally empty. See module docs for the planned algorithm.
}
