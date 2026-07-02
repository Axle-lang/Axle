//! HIR query helpers — read-only derivations that "ask the HIR a
//! question" by walking a subtree (which locals does this read/write? does
//! this block contain shape X?).
//!
//! Built on [`crate::visitor`] (the traversal machinery) but distinct from
//! it: the visitor defines *how to walk*, these define *what to collect*.
//! Distinct from [`crate::build`] (which constructs HIR).

pub mod local_collect;
pub mod probes;

pub use local_collect::{collect_local_reads, collect_local_writes};
