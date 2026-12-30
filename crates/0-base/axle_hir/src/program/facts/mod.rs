//! What a sema analysis proved *about a class* or about a loop guard, kept
//! beside the program rather than on one of its nodes.
//!
//! Entry invariant: a fact here is absent until its analysis ran, and
//! absence reads as "nothing proven". Exit: the readers are the passes
//! and lowerers that consult the fact at a use site.

pub mod class_facts;
pub mod class_invariant;
pub mod enum_teardown;
pub mod loop_guard;
pub mod ownership_proofs;
pub mod return_bound;
