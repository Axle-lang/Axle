//! Facts about a class: its provenance, layout policy, the members sema
//! nominated for it, and the sets a membership test compares a tag against.
//! Split by the question asked, not the table answered: [`layout`] says where a
//! field sits, [`naming`] what a class is called, [`policy`] what its instances
//! carry, [`hierarchy`] which classes satisfy a membership test, and [`registry`]
//! is the one lookup per `TypeIndices` map. Re-exported flat, so a lowerer asks
//! `read::class::<question>` without naming the holder.

mod hierarchy;
mod layout;
mod naming;
mod policy;
mod registry;

pub(in crate::hir_codegen) use hierarchy::{
    base_chain, catch_accepts, descendants, exception_registrations, has_subclass,
    trait_destroy_fn, trait_dispatch_rows, trait_implementers,
};
pub(in crate::hir_codegen) use layout::{
    field_count, field_slot, field_slots, field_type, has_inlined_children, inlined_child,
    layout_repr,
};
pub(in crate::hir_codegen) use naming::{
    handle_ctor, is_heap_class, is_stdlib_handle, is_throwable, qualified_name,
    stdlib_exception_name,
};
pub(in crate::hir_codegen) use policy::{keeps_rtti_header, needs_zero_init};
pub(in crate::hir_codegen) use registry::{all_classes, constructor, destructor};
