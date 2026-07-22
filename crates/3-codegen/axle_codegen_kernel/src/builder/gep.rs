//! General pointer arithmetic — the guarded `getelementptr` family.
//!
//! The safe field GEP ([`FnBuilder::struct_gep`]) covers an aggregate's
//! declared fields; everything else — an element at a computed index, a
//! header slot behind a user-visible pointer — is *general* pointer
//! arithmetic, which inkwell marks `unsafe` because nothing in the type
//! system keeps the computed address inside the allocation.
//!
//! That obligation belongs to the caller and cannot be discharged here, so
//! these wrappers stay `unsafe fn` and propagate it. What they do own is the
//! *mechanism*: the builder handle, the block-position guard, and the
//! [`IrError`] mapping every other op already goes through. Without them each
//! call site reaches for `builder.build_in_bounds_gep` directly and re-derives
//! that plumbing — the one hole in an otherwise closed surface.
//!
//! This is the sole module allowed `unsafe` in the crate: it exists so the
//! rest of the back-end never writes a raw inkwell GEP again, and so the
//! reasoning lives in one audited place instead of at every site.

// The crate is `deny(unsafe_code)`; this module is the single documented
// exemption. `deny` rather than `forbid` at the crate root exists only to
// make this `allow` expressible — no other module may repeat it.
#![allow(unsafe_code)]

use axle_common::limits::{SHARED_SIZE_OFFSET, SHARED_STRONG_OFFSET, SHARED_WEAK_OFFSET};
use inkwell::types::{ArrayType, BasicType, BasicTypeEnum};
use inkwell::values::{IntValue, PointerValue};

use super::{FnBuilder, IrResult};

/// How an indexable buffer lays its elements out, and — inseparably — the
/// LLVM type the element GEP addresses through.
///
/// This is the crux the type exists to protect: a two-index `[0, i]` GEP is
/// correct *only* on an array-typed pointee, and a flat `[i]` GEP *only* on
/// an element-typed pointee. Splitting "which GEP shape" (a bool) from
/// "which pointee type" across two call-site computations lets them drift —
/// a `[0, i]` on a scalar pointee, or a `[i]` on an array, silently computes
/// the wrong address. Carrying both in one value makes that mismatch
/// unrepresentable: [`FnBuilder::element_gep`] reads the shape and cannot
/// pair the wrong index count with the wrong pointee.
#[derive(Debug, Clone, Copy)]
pub enum ElemGep<'ctx> {
    /// The element sits inline in a fixed `[N x T]` array (a `T[N]` stored
    /// in its parent object). Addressed with `[0, i]` on the array type:
    /// index 0 steps over the single array, `i` selects the element.
    Inline(ArrayType<'ctx>),
    /// The element sits in a flat `T`-typed buffer reached through a
    /// pointer (a heap allocation). Addressed with `[i]` striding by the
    /// element type.
    Flat(BasicTypeEnum<'ctx>),
}

impl<'ctx> ElemGep<'ctx> {
    /// The pointee type the GEP walks through — the array type for
    /// [`Self::Inline`], the element type for [`Self::Flat`]. A caller keys
    /// a GEP CSE cache on this so the two shapes never collide.
    pub fn pointee(self) -> BasicTypeEnum<'ctx> {
        match self {
            ElemGep::Inline(arr) => arr.as_basic_type_enum(),
            ElemGep::Flat(elem) => elem,
        }
    }

    /// `true` for the inline `[0, i]` shape — for a cache key that must
    /// distinguish it from the flat `[i]` shape addressing the same base.
    pub fn is_inline(self) -> bool {
        matches!(self, ElemGep::Inline(_))
    }
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// `getelementptr inbounds` — the address of the `indices`-th element of
    /// a `pointee_ty` array/pointer at `ptr`.
    ///
    /// `inbounds` lets LLVM assume the result stays within the allocation and
    /// fold the arithmetic accordingly; violating that is undefined behaviour,
    /// not a wrong address.
    ///
    /// # Safety
    /// Every index must keep the computed address within the same allocation
    /// as `ptr` (one-past-the-end is allowed, dereferencing it is not). The
    /// caller carries the bounds proof — typically a stamped bounds fact or a
    /// header length read back from the buffer itself.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the block is already terminated; otherwise
    /// propagates an inkwell [`BuilderError`].
    pub unsafe fn gep_in_bounds<T: BasicType<'ctx>>(
        &self,
        pointee_ty: T,
        ptr: PointerValue<'ctx>,
        indices: &[IntValue<'ctx>],
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        self.require_open_block("gep on an already-terminated block")?;
        // SAFETY: the in-bounds obligation is the caller's, propagated by this
        // fn being `unsafe`. Nothing is dereferenced here — a GEP is an address
        // computation, so the emission itself cannot fault.
        Ok(unsafe {
            self.builder
                .build_in_bounds_gep(pointee_ty, ptr, indices, name)
        }?)
    }

    /// `getelementptr` **without** `inbounds` — for an address the caller
    /// cannot prove stays inside the allocation, so LLVM must not assume it.
    ///
    /// Prefer [`Self::gep_in_bounds`]: dropping `inbounds` costs the folding
    /// it enables. This exists for the deliberate out-of-object step (walking
    /// to a header that precedes the user pointer is *inside* the allocation
    /// and belongs on the `inbounds` path — use [`Self::byte_gep`]).
    ///
    /// # Safety
    /// The computed address must be one the caller is entitled to form.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the block is already terminated; otherwise
    /// propagates an inkwell [`BuilderError`].
    pub unsafe fn gep<T: BasicType<'ctx>>(
        &self,
        pointee_ty: T,
        ptr: PointerValue<'ctx>,
        indices: &[IntValue<'ctx>],
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        self.require_open_block("gep on an already-terminated block")?;
        // SAFETY: as `gep_in_bounds` — the obligation is the caller's and the
        // emitted instruction only computes an address.
        Ok(unsafe { self.builder.build_gep(pointee_ty, ptr, indices, name) }?)
    }

    /// `getelementptr inbounds i8, ptr, offset` — a byte-granular step from
    /// `ptr`, the shape a header slot behind a user-visible pointer needs
    /// (a negative `offset` walks back into the header).
    ///
    /// Spelled `i8` so the offset is a byte count and needs no scaling by a
    /// pointee size the caller would otherwise recompute.
    ///
    /// # Safety
    /// `offset` must land within `ptr`'s allocation. For a header read that
    /// means the buffer genuinely carries the header the offset assumes —
    /// a headerless buffer walked with a header offset reads whatever precedes
    /// the allocation.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the block is already terminated; otherwise
    /// propagates an inkwell [`BuilderError`].
    pub unsafe fn byte_gep(
        &self,
        ptr: PointerValue<'ctx>,
        offset: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        let i8_ty = self.ctx.i8_type();
        // SAFETY: the caller's in-allocation obligation, propagated by this fn
        // being `unsafe`; `gep_in_bounds` performs the position guard.
        unsafe { self.gep_in_bounds(i8_ty, ptr, &[offset], name) }
    }

    /// Pointer to the `u32` **strong** count of the `Shared<T>` object whose
    /// payload is `user_ptr` (refcount-header offset 0). See
    /// [`Self::shared_header_field`] for why these are safe.
    pub fn shared_strong_field(
        &self,
        user_ptr: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        self.shared_header_field(user_ptr, SHARED_STRONG_OFFSET, name)
    }

    /// Pointer to the `u32` **weak** count of the `Shared<T>` object whose
    /// payload is `user_ptr` (refcount-header offset 4).
    pub fn shared_weak_field(
        &self,
        user_ptr: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        self.shared_header_field(user_ptr, SHARED_WEAK_OFFSET, name)
    }

    /// Pointer to the `u64` payload-**size** field of the `Shared<T>` object
    /// whose payload is `user_ptr` (refcount-header offset 8), read on dealloc.
    pub fn shared_size_field(
        &self,
        user_ptr: PointerValue<'ctx>,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        self.shared_header_field(user_ptr, SHARED_SIZE_OFFSET, name)
    }

    /// The one place a `Shared<T>` refcount-header offset is materialised into
    /// a GEP. Unlike the general `unsafe` GEP family, these accessors are
    /// **safe**: the offset is a compile-time constant from
    /// [`axle_common::limits`] and the in-allocation obligation is discharged
    /// by the shared-alloc invariant — `user_ptr` always carries a
    /// `SHARED_HEADER_SIZE`-byte header before it, so offsets 0/4/8 within that
    /// header stay inside the allocation. Centralising the three field offsets
    /// here keeps codegen from hand-writing `-16` / `-12` / `-8` and from
    /// drifting off the runtime that allocates and frees the block.
    fn shared_header_field(
        &self,
        user_ptr: PointerValue<'ctx>,
        offset: i64,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        let off = self.const_i64(offset);
        // SAFETY: discharged by the shared-alloc header invariant documented
        // above — the constant offset lands inside `user_ptr`'s allocation.
        unsafe { self.byte_gep(user_ptr, off, name) }
    }

    /// `getelementptr inbounds` to the `idx`-th element of an indexable
    /// buffer at `ptr`, dispatched on `shape` (see [`ElemGep`]).
    ///
    /// - [`ElemGep::Inline`] emits `[0, idx]` on the array type (`0` is a
    ///   fixed `i32`, matching the C/clang shape for a `T[N]` field).
    /// - [`ElemGep::Flat`] emits `[idx]` on the element type.
    ///
    /// Because `shape` binds the index count to the pointee type, the
    /// wrong-shape/wrong-pointee mismatch — the corruption a hand-paired
    /// `bool` + type invites — cannot be expressed here.
    ///
    /// # Safety
    /// `idx` must keep the computed address within `ptr`'s allocation (the
    /// caller carries a bounds proof — a runtime `Checked` trap or a stamped
    /// static bound), exactly as [`Self::gep_in_bounds`] requires.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the block is already terminated; otherwise
    /// propagates an inkwell [`BuilderError`].
    pub unsafe fn element_gep(
        &self,
        shape: ElemGep<'ctx>,
        ptr: PointerValue<'ctx>,
        idx: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        // SAFETY: the caller's in-bounds obligation, propagated by this fn
        // being `unsafe`; `gep_in_bounds` performs the position guard.
        match shape {
            ElemGep::Inline(arr) => {
                let zero = self.ctx.i32_type().const_zero();
                unsafe { self.gep_in_bounds(arr, ptr, &[zero, idx], name) }
            }
            ElemGep::Flat(elem) => unsafe { self.gep_in_bounds(elem, ptr, &[idx], name) },
        }
    }
}
