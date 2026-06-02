//! The hidden `__type_id : i32` RTTI slot of a class struct.
//!
//! `decl_types::declare_all` lays every class out as *user fields
//! first, then one trailing `i32` slot*. This module is the single
//! owner of **where** that slot lives (its LLVM field index) and
//! **how** it is addressed, so the three sites that touch it can never
//! drift on the index:
//!
//! * write — `alloc::heap::stamp_type_id` (direct `new T()`),
//! * write — `concurrency::thunk` (the spawn ctor thunk, on a worker),
//! * read  — `expr::rtti::type_check` (`x is T`).
//!
//! Allocation sites stamp the slot with the most-derived `TypeId.0`
//! right after the constructor returns; the read site loads it and
//! compares against the static descendant set.

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::TypeId;
use inkwell::types::StructType;
use inkwell::values::PointerValue;

/// LLVM field index of the trailing `__type_id` slot for a class with
/// `field_count` user fields. The slot is appended directly after the
/// user fields (see `decl_types::declare_all`), so the index *is* the
/// user-field count. The single definition of that convention.
fn tag_slot_index(field_count: usize) -> u32 {
    field_count as u32
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// GEP to the `__type_id` slot of `ptr` (a `st`-typed class
    /// instance). The one place the slot offset is materialised — both
    /// the stamp (allocation) and the load (`is` check) route here.
    pub(in crate::hir_codegen) fn tag_slot_ptr(
        &self,
        st: StructType<'ctx>,
        ptr: PointerValue<'ctx>,
        field_count: usize,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        Ok(self.mcg.builder.build_struct_gep(
            st,
            ptr,
            tag_slot_index(field_count),
            labels::LL_RTTI_TAG_PTR,
        )?)
    }

    /// Stamp the most-derived `TypeId.0` into the `__type_id` slot of a
    /// freshly-constructed `st`-typed class instance. Callers own the
    /// `field_count` lookup (and its miss policy — silent skip for the
    /// guarded `new` path, hard error for the spawn thunk).
    pub(in crate::hir_codegen) fn stamp_tag(
        &self,
        st: StructType<'ctx>,
        ptr: PointerValue<'ctx>,
        field_count: usize,
        type_id: TypeId,
    ) -> Result<(), CodegenError> {
        let tag_ptr = self.tag_slot_ptr(st, ptr, field_count)?;
        let i32_ty = self.context.i32_type();
        self.mcg
            .builder
            .build_store(tag_ptr, i32_ty.const_int(type_id.0 as u64, false))?;
        Ok(())
    }
}
