//! HIR query helpers — read-only derivations over the HIR: walks that "ask
//! a question" (which locals does this read/write? does this block contain
//! shape X?), control-flow predicates, and derived indices.
//!
//! Built on [`crate::visitor`] (the traversal machinery) but distinct from
//! it: the visitor defines *how to walk*, these define *what to derive*.
//! Distinct from [`crate::build`] (which constructs HIR).

mod classes;
mod flow;
mod inventory;
mod locals;
mod lookup;
mod memory;
mod places;
mod vectors;

pub use classes::{exception_coverage, type_relations};
pub use flow::{
    call_result, control_flow, loop_presence, probes, return_sites, search, statement_count,
    trip_count,
};
pub use inventory::{emitted_bodies, guard_sites, indexed_accesses};
pub use locals::{binders, local_collect, local_mentions, param_copies};
pub use lookup::{destructors, function_extent, indices, span_index};
pub use memory::{array_fill, borrowed_return, memory_effects, recomputable, window_checks};
pub use places::{field_chain, field_slot_writes, named_type, place, place_peel};
pub use vectors::{
    carried_float_mode, float_values, gather_lanes, raw_gather, raw_reader, vector_lanes,
};

pub use call_result::CallResult;
pub use carried_float_mode::CarriedFloatMode;
pub use field_slot_writes::FieldSlotWrites;
pub use gather_lanes::GatherLanes;
pub use local_collect::{record_binding_write, value_escapes_block, BindingReads, BindingWrites};
pub use memory_effects::MemoryEffects;
pub use param_copies::ParamCopy;
pub use raw_reader::RawReaders;
pub use search::Probe;
