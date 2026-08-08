//! The dominance oracle, whole: who dominates whom, where a dominated fact
//! stops holding, what always runs after a point, and which blocks form a loop.
//!
//! # Role
//!
//! [`DomTree`] answers the first question. The other three are what a
//! flow-sensitive analysis asks *next*, and each has one correct derivation
//! from the tree — so they live beside it rather than being re-derived, subtly
//! differently, by each consumer:
//!
//! - [`DomFrontier`] — the blocks a fact proven at `b` stops being guaranteed
//!   at. Where a merge undoes what a branch established.
//! - [`PostDomTree`] — "does `a` always run after `b`?", the question a cleanup
//!   or a drop placement is about. It is dominance on the reversed graph, and
//!   getting the reversal right (one virtual exit behind however many real ones)
//!   is exactly the part each consumer would get subtly wrong.
//! - [`LoopForest`] — the *body* of a loop, not just its header. A back-edge
//!   target says where a loop starts; nesting depth, hoisting and "does this run
//!   every iteration" all need to know which blocks are inside.
//!
//! # Irreducibility is reported, never absorbed
//!
//! A retreating edge whose target does not dominate its source belongs to no
//! natural loop: the region it closes has two entries, and treating it as a loop
//! would let an analysis assume a header every path through the region passes.
//! [`LoopForest::irreducible_edges`] hands those edges back, so a caller that
//! needs soundness can abandon the function instead of reasoning about a loop
//! that is not one.
//!
//! Language-agnostic (L0, R-09): predecessor lists of bare `usize`, block ids as
//! [`BlockId`]. Nothing here names an Axle type.

pub mod frontier;
pub mod loops;
pub mod post;

pub use frontier::DomFrontier;
pub use loops::{LoopForest, NaturalLoop};
pub use post::PostDomTree;

/// Re-exported so the dominance queries are reachable from one module path.
pub use crate::graph::dominators::{BlockId, DomTree};
