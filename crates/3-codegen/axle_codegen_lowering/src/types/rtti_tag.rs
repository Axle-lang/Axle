//! The hidden `__type_id` RTTI slot of a class struct, at the width
//! [`abi::rtti::TAG_KIND`] declares.
//!
//! The slot exists so a `type_check` and a trait dispatch can answer *what is
//! this object's concrete class* without a vtable walk.
//!
//! A normal class holds a **name-keyed** id, an FNV-1a hash of its qualified
//! name, because a `TypeId` is minted per compilation and the stdlib's
//! per-module bitcode blobs are merged into one, which would renumber every id
//! a stamped tag had baked in.
//!
//! A throwable class holds its `TypeId`, the number `main`'s prologue
//! registers under the class's name in the runtime's exception-class table
//! (`axle_register_exception_classes`, built from
//! `read::class::exception_registrations`) so a native throw can find the class
//! by name.
//!
//! That id belongs to one compilation, so a stdlib exception, whose id
//! differs between the stdlib build and a user build, is thrown by name
//! (`read::class::stdlib_exception_name`) and never compared across the two.
//!
//! This module is the single owner of **where** the slot lives, **how** user
//! fields shift around it, and **what number goes in it**, so the write sites
//! (`alloc::heap::construct_into`, `concurrency::launch::constructor_launch`) and the read sites
//! (`expr::rtti::type_check`, trait dispatch) cannot drift on layout or value.
//! A normal class's tag is **leading**, the sole hidden header slot before its
//! first user field ([`CLASS_HEADER_SLOTS`]), shifting every user field, so the
//! field GEPs the rest of codegen emits come through here. A throwable class's
//! is **trailing**, keeping its user-visible field offsets (and the runtime
//! `ExceptionPayload` ABI's `message` at offset 0) as in the non-throwing
//! layout.
//!
//! A **monomorphic** class carries none, since nothing can downcast to a
//! class with no subclass; structs, enums and coroutine frames carry none
//! either.

use axle_common::abi;
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Addr, Int, Pointer};
use axle_codegen_llvm_kernel::types::{Repr, StructRepr};

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::read::class;
use crate::{read, ProgramCodegen};

/// Hidden header slots a normal class carries before its first user field: the
/// leading `__type_id` tag. Throwable classes (trailing tag) and structs carry
/// none.
pub(crate) const CLASS_HEADER_SLOTS: u32 = 1;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Whether `ty` carries the leading `__type_id` header (index 0): a normal,
    /// polymorphically observed class. Throwable classes (trailing tag),
    /// structs, enums and classes sema proved monomorphic
    /// ([`axle_hir_core::verdict::RttiLayout::Tagless`]) do not.
    pub(crate) fn class_has_rtti_header(&self, ty: TypeId) -> bool {
        self.class_def(ty).is_some()
            && !read::class::is_throwable(self, ty)
            && read::class::keeps_rtti_header(self, ty)
    }

    /// Whether `ty`'s layout reserves a `__type_id` slot at all: leading for a
    /// polymorphic normal class, trailing for a throwable one. The single gate
    /// the write sites (`alloc::heap`, `concurrency::launch::thunk`) share so a stamp
    /// never GEPs a slot the layout omitted.
    pub(crate) fn class_carries_tag(&self, ty: TypeId) -> bool {
        self.class_has_rtti_header(ty)
            || (self.class_def(ty).is_some() && read::class::is_throwable(self, ty))
    }

    /// The user field count of class `ty` (0 for a non-class), placing a
    /// throwable class's trailing tag past its fields; the count is
    /// `class::field_count`.
    fn class_field_count(&self, ty: TypeId) -> u32 {
        self.class_def(ty)
            .map_or(0, |_| class::field_count(self, ty) as u32)
    }

    /// LLVM field index of the `__type_id` slot: 0 for a header class, one past
    /// the user fields for a throwable class.
    fn tag_slot_index(&self, ty: TypeId) -> u32 {
        if self.class_has_rtti_header(ty) {
            0
        } else {
            self.class_field_count(ty)
        }
    }

    /// Physical LLVM field index of a user field's logical (source) index: the
    /// single translation between the order sema stamps on `HirFieldExpr.index`
    /// and the LLVM struct. A header class's fields shift by
    /// [`CLASS_HEADER_SLOTS`]; throwable classes, monomorphic classes and structs
    /// map 1:1 up to sema's field permutation.
    pub(crate) fn phys_field_index(&self, ty: TypeId, logical: FieldIndex) -> u32 {
        // Sema's packing permutes the user fields among themselves; the header
        // sits in front of all of them.
        class::field_slot(self, ty, logical) + self.class_header_slots(ty)
    }

    /// How many slots precede the user fields: one for a normal class's leading
    /// `__type_id`, zero otherwise. Not derived from `phys_field_index(ty, 0)`,
    /// since sema may permute the fields and logical field 0 can land anywhere.
    pub(crate) fn class_header_slots(&self, ty: TypeId) -> u32 {
        if self.class_has_rtti_header(ty) {
            CLASS_HEADER_SLOTS
        } else {
            0
        }
    }

    /// The address of the `__type_id` slot of `ptr`, a `st`-typed instance of
    /// class `ty`; the stamp and every load (`is` check, trait dispatch) route
    /// here.
    pub(crate) fn tag_slot_ptr(
        &self,
        st: StructRepr<'ctx>,
        ptr: Pointer<'ctx>,
        ty: TypeId,
    ) -> Result<Addr<'ctx>, CodegenError> {
        Ok(self
            .ir()
            .struct_gep(st, ptr, self.tag_slot_index(ty), labels::LL_RTTI_TAG_PTR)?)
    }

    /// The tag of a receiver whose concrete class is not known statically,
    /// loaded as an integer: what a trait dispatch and a trait-typed teardown
    /// `switch` on.
    pub(crate) fn load_header_tag(
        &self,
        ptr: Pointer<'ctx>,
        label: &str,
    ) -> Result<Int<'ctx>, CodegenError> {
        let loaded = self.ir().load_at(self.header_tag_ptr(ptr), label)?;
        Ok(downcast::expect_int(
            loaded,
            "an RTTI tag slot holds an integer",
        )?)
    }

    /// The `__type_id` slot of a receiver whose concrete class is not known
    /// statically (a trait-typed value, or one upcast to a base).
    ///
    /// No GEP: every such receiver is a header class, so its tag is the leading
    /// word at the object's own address. Sema's E0609 guarantees it by forbidding
    /// a throwable class from implementing a trait; reading offset 0 on a
    /// throwable one would take the `message` pointer for a tag.
    pub(crate) fn header_tag_ptr(&self, ptr: Pointer<'ctx>) -> Addr<'ctx> {
        let holds: Repr<'ctx> = self.ir().int_type_of(abi::rtti::TAG_KIND).into();
        Addr::assume(ptr, holds)
    }

    /// `ty`'s runtime tag as an LLVM constant at the slot's width. The stamp and
    /// every reader mint it here, so a case label and the stamped value cannot
    /// differ in number or width.
    ///
    /// # Errors
    /// Propagates [`Self::rtti_tag_value`]'s.
    pub(crate) fn rtti_tag_const(&self, ty: TypeId) -> Result<Int<'ctx>, CodegenError> {
        let tag = self.rtti_tag_value(ty)?;
        Ok(self
            .ir()
            .const_of_kind(abi::rtti::TAG_KIND, i128::from(tag)))
    }

    /// Stamps `ty`'s runtime tag ([`Self::rtti_tag_value`]) into the `__type_id`
    /// slot of a fresh `st`-typed instance, `ty` being the most-derived class. A
    /// class with no slot stamps nothing.
    pub(crate) fn stamp_tag(
        &self,
        st: StructRepr<'ctx>,
        ptr: Pointer<'ctx>,
        ty: TypeId,
    ) -> Result<(), CodegenError> {
        // A monomorphic class has no slot; a stamp would GEP past its fields.
        if !self.class_carries_tag(ty) {
            return Ok(());
        }
        let tag_ptr = self.tag_slot_ptr(st, ptr, ty)?;
        let tag = self.rtti_tag_const(ty)?;
        self.ir().store_at(tag_ptr, tag)?;
        Ok(())
    }

    /// The number stamped into `ty`'s `__type_id` and compared by every reader:
    /// the class's `TypeId` for a throwable, else the hash of its qualified
    /// name (see the module docs).
    ///
    /// # Errors
    /// When `ty` has no recoverable name: a type observed through its tag with
    /// no identity to hash means the layout that reserved the slot and the
    /// definition behind it disagree.
    pub(crate) fn rtti_tag_value(&self, ty: TypeId) -> Result<u32, CodegenError> {
        if read::class::is_throwable(self, ty) {
            return Ok(u32::from(ty));
        }
        let name = read::class::qualified_name(self, ty)
            .ok_or_else(|| internal_err(msg::rtti_tag_type_has_no_name(ty)))?;
        Ok(abi::rtti::tag_for_name(&name))
    }
}

#[cfg(test)]
#[path = "rtti_tag_tests.rs"]
mod tests;
