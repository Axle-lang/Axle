//! The hidden `__type_id` RTTI slot of a class struct, at the width
//! [`abi::rtti::TAG_KIND`] declares.
//!
//! The slot exists so a `type_check` and a trait dispatch can answer *what is
//! this object's concrete class* without a vtable walk. It holds the class's
//! **name-keyed** id — an FNV-1a hash of the class name, never a `TypeId` —
//! because a `TypeId` is minted per module and the stdlib's per-module bitcode
//! blobs are merged into one, which would renumber every id a stamped tag had
//! baked in.
//!
//! This module is the single owner of **where** the slot lives, **how** user
//! fields shift around it, and **what number goes in it**, so the write sites
//! (`alloc::heap::stamp_type_id`, `concurrency::thunk`) and the read sites
//! (`expr::rtti::type_check`, trait dispatch) never drift on the layout or on
//! the value (CONV-001). Three families: a normal class's tag is **leading**,
//! the sole hidden header slot before its first user field
//! ([`CLASS_HEADER_SLOTS`]); a throwable class's is **trailing**, so its
//! user-visible field offsets match the non-throwing layout; and a
//! **monomorphic** class carries none, since nothing can downcast to a class
//! with no subclass. Structs, enums and coroutine frames carry none either.
//!
//! The layout families, the `TAG_KIND` width and the name-keyed value are
//! developed in the type-mapping page.
//!
//! The tag's offset is the module's own: a normal class's header slot sits at
//! byte 0 and shifts every user field by [`CLASS_HEADER_SLOTS`], so the field
//! GEPs the rest of codegen emits must come through here rather than recompute
//! the layout. A throwable class pays the slot on the other end for the same
//! reason in reverse — its field offsets then match the non-throwing layout.

use axle_common::abi;
use axle_hir::TypeId;

use axle_codegen_kernel::ir::{Addr, Int, Pointer};
use axle_codegen_kernel::types::{Repr, StructRepr};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::read::class;
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

/// Number of hidden header slots a normal class carries before its first
/// user field — the leading `__type_id` tag. Throwable classes (trailing
/// tag) and structs carry none.
pub(in crate::hir_codegen) const CLASS_HEADER_SLOTS: u32 = 1;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// `true` iff `ty` is a class that carries the leading `__type_id`
    /// RTTI header (index 0). A normal, polymorphically-observed class
    /// does; throwable classes keep the trailing-tag runtime ABI,
    /// structs/enums carry no tag, and a class sema proved monomorphic
    /// ([`axle_hir::RttiLayout::Tagless`]) drops the header entirely — all
    /// return `false`.
    pub(in crate::hir_codegen) fn class_has_rtti_header(&self, ty: TypeId) -> bool {
        self.class_def(ty).is_some()
            && !read::class::is_throwable(self, ty)
            && read::class::keeps_rtti_header(self, ty)
    }

    /// `true` iff `ty`'s layout reserves a `__type_id` slot at all —
    /// leading for a polymorphic normal class, trailing for a throwable
    /// class. A monomorphic class carries none, so its allocation must
    /// **not** stamp a tag. The single gate the write sites
    /// (`alloc::heap`, `concurrency::thunk`) share so a stamp never GEPs
    /// a slot the layout omitted.
    pub(in crate::hir_codegen) fn class_carries_tag(&self, ty: TypeId) -> bool {
        self.class_has_rtti_header(ty)
            || (self.class_def(ty).is_some() && read::class::is_throwable(self, ty))
    }

    /// Number of user fields on `ty`, or 0 if it is not a class. Used to
    /// place a throwable class's trailing tag past its user fields. The count
    /// itself is `class::field_count`, the one door for it; the class test here
    /// only supplies the 0 for a non-class, a shape no tagged class reaches.
    fn class_field_count(&self, ty: TypeId) -> u32 {
        self.class_def(ty)
            .map_or(0, |_| class::field_count(self, ty) as u32)
    }

    /// LLVM field index of the `__type_id` slot for `ty`: index 0 for a
    /// header class (stable, polymorphic-readable), or one past the user
    /// fields for a throwable class (fixed runtime ABI).
    fn tag_slot_index(&self, ty: TypeId) -> u32 {
        if self.class_has_rtti_header(ty) {
            0
        } else {
            self.class_field_count(ty)
        }
    }

    /// Physical LLVM field index for a user field's logical (source)
    /// index on `ty`. A header class prepends the `__type_id` tag, so its
    /// fields shift by [`CLASS_HEADER_SLOTS`]; throwable classes (trailing
    /// tag), monomorphic classes (no tag), and structs map 1:1. The single
    /// translation point between the source-level field order sema stamps
    /// on `HirFieldExpr.index` and the LLVM struct layout.
    pub(in crate::hir_codegen) fn phys_field_index(&self, ty: TypeId, logical: u32) -> u32 {
        // Two independent displacements, composed in the only order that makes
        // sense: sema's packing permutes the *user* fields among themselves,
        // and the header (when there is one) sits in front of all of them.
        class::field_slot(self, ty, logical) + self.class_header_slots(ty)
    }

    /// How many slots precede the user fields — one for a normal class's
    /// leading `__type_id`, zero otherwise.
    ///
    /// Read as a fact rather than derived from `phys_field_index(ty, 0)`, which
    /// answered the same question only while the map was a shift: once sema may
    /// permute the fields, logical field 0 can land anywhere and that spelling
    /// silently stops meaning "header slots".
    pub(in crate::hir_codegen) fn class_header_slots(&self, ty: TypeId) -> u32 {
        if self.class_has_rtti_header(ty) {
            CLASS_HEADER_SLOTS
        } else {
            0
        }
    }

    /// GEP to the `__type_id` slot of `ptr` (a `st`-typed instance of
    /// class `ty`). The one place the slot offset is materialised — both
    /// the stamp (allocation) and every load (`is` check, trait
    /// dispatch) route here.
    pub(in crate::hir_codegen) fn tag_slot_ptr(
        &self,
        st: StructRepr<'ctx>,
        ptr: Pointer<'ctx>,
        ty: TypeId,
    ) -> Result<Addr<'ctx>, CodegenError> {
        Ok(self
            .ir()
            .struct_gep(st, ptr, self.tag_slot_index(ty), labels::LL_RTTI_TAG_PTR)?)
    }

    /// The `__type_id` slot of a receiver whose concrete class is not known
    /// statically — a trait-typed value, or one upcast to a base.
    ///
    /// No GEP: every such receiver is a header class, so its tag is the leading
    /// word and its address is the object's own. That the receiver *is* one is
    /// sema's E0609, which forbids a throwable class from implementing a trait
    /// — a throwable one keeps its tag trailing, and reading offset 0 on it
    /// would take the `message` pointer for a tag. The claim is stated here,
    /// once, instead of at each site that would otherwise spell the width
    /// beside a raw load.
    pub(in crate::hir_codegen) fn header_tag_ptr(&self, ptr: Pointer<'ctx>) -> Addr<'ctx> {
        let holds: Repr<'ctx> = self.ir().int_type_of(abi::rtti::TAG_KIND).into();
        Addr::assume(ptr, holds)
    }

    /// `ty`'s runtime tag as an LLVM constant, at the width the slot holds.
    ///
    /// The stamp and every reader mint their number here, so a case label and
    /// the value the allocation wrote cannot differ in either the number or the
    /// width it is compared at.
    ///
    /// # Errors
    /// Propagates [`Self::rtti_tag_value`]'s.
    pub(in crate::hir_codegen) fn rtti_tag_const(
        &self,
        ty: TypeId,
    ) -> Result<Int<'ctx>, CodegenError> {
        let tag = self.rtti_tag_value(ty)?;
        Ok(self
            .ir()
            .const_of_kind(abi::rtti::TAG_KIND, i128::from(tag)))
    }

    /// Stamp `ty`'s runtime tag ([`Self::rtti_tag_value`]) into the
    /// `__type_id` slot of a freshly-constructed `st`-typed instance, `ty`
    /// being the most-derived class. A class carrying no slot stamps nothing.
    pub(in crate::hir_codegen) fn stamp_tag(
        &self,
        st: StructRepr<'ctx>,
        ptr: Pointer<'ctx>,
        ty: TypeId,
    ) -> Result<(), CodegenError> {
        // A monomorphic class reserves no tag slot; stamping one would GEP
        // past its fields. The layout owns the decision — skip the write
        // to match it.
        if !self.class_carries_tag(ty) {
            return Ok(());
        }
        let tag_ptr = self.tag_slot_ptr(st, ptr, ty)?;
        let tag = self.rtti_tag_const(ty)?;
        self.ir().store_at(tag_ptr, tag)?;
        Ok(())
    }

    /// The number stamped into `ty`'s `__type_id`, and the number every reader
    /// compares against. See the module docs for why a normal class's is
    /// derived from its name and a throwable's is not.
    ///
    /// # Errors
    /// [`CodegenError`] when `ty` has no recoverable name — a type observed
    /// through its tag with no identity to derive one from is a drift between
    /// the layout that reserved the slot and the definition behind it.
    pub(in crate::hir_codegen) fn rtti_tag_value(&self, ty: TypeId) -> Result<u32, CodegenError> {
        if read::class::is_throwable(self, ty) {
            return Ok(ty.0);
        }
        let name = read::class::qualified_name(self, ty)
            .ok_or_else(|| internal_err(msg::rtti_tag_type_has_no_name(ty)))?;
        Ok(abi::rtti::tag_for_name(&name))
    }
}
