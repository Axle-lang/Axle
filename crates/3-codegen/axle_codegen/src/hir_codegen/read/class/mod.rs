//! Facts about a class: its provenance, its layout policy, the members sema
//! nominated for it, and the sets a membership test compares a tag against.
//!
//! Read by the pass-1 type declaration, by the allocation pipeline, and by the
//! RTTI / exception lowerers. Split by the question asked, not by the table
//! answered: [`layout`] says where a field sits, [`naming`] what a class is and
//! is called, [`policy`] what its instances carry, [`hierarchy`] which classes
//! satisfy a membership test, and [`registry`] is the one lookup per
//! `TypeIndices` map.
//!
//! Re-exported flat, so a lowerer keeps asking `read::class::<question>`
//! without naming which of the five holds the answer.

mod hierarchy;
mod layout;
mod naming;
mod policy;
mod registry;

pub(in crate::hir_codegen) use hierarchy::{
    base_chain, catch_accepts, descendants, exception_registrations, has_subclass,
    trait_dispatch_rows, trait_implementers,
};
pub(in crate::hir_codegen) use layout::{
    field_count, field_slot, field_slots, field_type, has_inlined_children, inlined_child,
    layout_repr,
};
pub(in crate::hir_codegen) use naming::{
    exception_name, handle_ctor, is_stdlib_exception, is_stdlib_handle, is_throwable,
    qualified_name,
};
pub(in crate::hir_codegen) use policy::{keeps_rtti_header, needs_zero_init};
pub(in crate::hir_codegen) use registry::{all_classes, constructor, destructor};
