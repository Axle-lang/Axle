//! Places: which one an expression names, and what writes to one.
//!
//! Four questions that look like syntax and are not. Each has one answer, and
//! each has already been answered twice by two consumers that then disagreed.
//!
//! - [`alias`] — peel the wrappers that name the *same* place (a cast, a
//!   reference, a value-position block whose tail is the place) without peeling
//!   a projection, which names a place *inside* a container. Two spellings that
//!   collide here are one allocation, and a missed collision registers a second
//!   cleanup on it.
//! - [`root`] — resolve the root `Local` / `Param` binding behind a chain of
//!   projections and indirections, so a mutation or an address-take is
//!   attributed to the slot it actually reaches.
//! - [`index`] — how an index expression relates to a loop's induction
//!   variable: fixed, affine, or unpredictable. Three answers, and the third is
//!   the access whose serial dependence an unroll factor exists to overlap.
//! - [`counts`] — the projection of `HirLocal::static_buf_count` over the
//!   bindings a body does not re-bind: the element counts a pass running
//!   *before* the analysis that clears the field may still prove a range with.
//!
//! "Which locals does a body re-bind?" is not among them: that walk derives no
//! place and needs nothing above the HIR, so it lives below this crate, once, as
//! [`axle_hir::collect_binding_writes`] — the one answer `counts` and every
//! `axle_sema` reader project.
//!
//! # Which way it errs
//!
//! Peeling *more* in [`alias`] makes two spellings collide, so a consumer sees
//! more aliases and declines a teardown it would otherwise have registered: it
//! opens a leak and closes a double free. A re-binding scan that misses a write
//! substitutes a value the running program does not hold, which becomes a wrong
//! bounds proof and then an out-of-bounds access. The matches that decide one
//! are total for that reason — a new expression kind has to be classified rather
//! than absorbed by a wildcard.

pub mod addr_taken;
pub mod alias;
pub mod counts;
pub mod escape;
pub mod index;
pub mod receiver;
pub mod root;
