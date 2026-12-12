//! How the type hierarchy is walked: the single-parent chain of a class
//! ([`walk_chain`]) and the visit order over a type's supertraits and
//! implemented interfaces ([`walk_ordered`]).
//!
//! The nodes are the caller's — a `TypeId`, a name, a scope entry — so one
//! driver holds the cycle and depth guards every hierarchy query needs.

pub mod chain;
pub mod ordered;

pub use chain::{walk_chain, Chain, ChainEnd};
pub use ordered::{walk_ordered, Order};
