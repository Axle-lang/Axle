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
pub mod call_result;
pub mod control_flow;
pub mod emitted_bodies;
pub mod exception_coverage;
pub mod field_chain;
pub mod field_slot_writes;
pub mod function_extent;
pub mod guard_sites;
pub mod indexed_accesses;
pub mod indices;
pub mod local_collect;
pub mod local_mentions;
pub mod memory_effects;
pub mod named_type;
pub mod param_copies;
pub mod place_peel;
pub mod probes;
pub mod return_sites;
pub mod span_index;
pub mod statement_count;
pub mod trip_count;
pub mod type_relations;
pub mod window_checks;

pub use call_result::CallResult;
pub use field_slot_writes::FieldSlotWrites;
pub use local_collect::{record_binding_write, value_escapes_block, BindingReads, BindingWrites};
pub use memory_effects::MemoryEffects;
pub use param_copies::ParamCopy;
