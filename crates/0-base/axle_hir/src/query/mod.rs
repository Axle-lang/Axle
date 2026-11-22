//! HIR query helpers — read-only derivations over the HIR: walks that "ask
//! a question" (which locals does this read/write? does this block contain
//! shape X?), control-flow predicates, and derived indices.
//!
//! Built on [`crate::visitor`] (the traversal machinery) but distinct from
//! it: the visitor defines *how to walk*, these define *what to derive*.
//! Distinct from [`crate::build`] (which constructs HIR).

pub mod array_fill;
pub mod binders;
pub mod borrowed_return;
pub mod control_flow;
pub mod exception_coverage;
pub mod field_chain;
pub mod guard_sites;
pub mod indexed_accesses;
pub mod indices;
pub mod local_collect;
pub mod local_mentions;
pub mod place_peel;
pub mod probes;
pub mod return_sites;
pub mod span_index;
pub mod trip_count;
pub mod type_relations;

pub use local_collect::{
    collect_binding_writes, collect_local_reads, collect_local_writes, record_binding_write,
    value_escapes_block, BindingWrites,
};
