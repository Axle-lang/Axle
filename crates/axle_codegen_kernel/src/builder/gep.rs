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

use inkwell::types::BasicType;
use inkwell::values::{IntValue, PointerValue};

use super::{FnBuilder, IrResult};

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
}
