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
use inkwell::types::{ArrayType, BasicType, BasicTypeEnum, StructType};
use inkwell::values::{
    BasicMetadataValueEnum, FunctionValue, InstructionValue, IntValue, PointerValue,
};
use inkwell::IntPredicate;

use super::{FnBuilder, IrError, IrResult, TERMINATED_GEP};

/// See [`FnBuilder::field_addr`].
const FIELD_ADDR_INDEX: &str = "field_addr: the struct declares no field at that index";
/// See [`FnBuilder::header_slot`].
const HEADER_SLOT_OFFSET: &str = "header_slot: the offset is not inside the declared header";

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

    /// The type the computed address **lands on** — which is not
    /// [`Self::pointee`] for the inline shape: a `[0, i]` walks through the
    /// `[N x T]` and arrives at a `T`.
    ///
    /// The two are asked in different places and confusing them is a
    /// wrong-width access, so each has its own name: `pointee` is what the GEP
    /// walks, this is what the resulting address holds.
    pub fn element_type(self) -> BasicTypeEnum<'ctx> {
        match self {
            ElemGep::Inline(arr) => arr.get_element_type(),
            ElemGep::Flat(elem) => elem,
        }
    }
}

/// Evidence that an index has been constrained to its allocation.
///
/// `inbounds` is a promise to LLVM, not a description: claim it on an index
/// that can run past the allocation and the optimiser is entitled to fold
/// against the claim — including deleting a bounds check a few instructions
/// later, which turns a clean trap into a wrong read. The obligation was
/// carried by an `unsafe` block and a `// SAFETY:` paragraph naming the guard
/// emitted above it, and nothing tied the two: moving the guard left the
/// paragraph behind, still true-looking.
///
/// So the claim is a value now. [`FnBuilder::guard_index`] mints one by
/// *emitting* the comparison and the branch that make an out-of-range index
/// unreachable — that one cannot be forged. [`InBounds::assume_static`] is the
/// other door, for an index a compile-time bound already settles, and it is
/// named so every unproven claim is one grep and carries its reason at the
/// site.
#[derive(Debug, Clone, Copy)]
pub struct InBounds {
    /// Why the index is in range, for the reader who finds this call.
    reason: &'static str,
}

impl InBounds {
    /// Claim the index is in range on the strength of a bound proven before
    /// emission — a static array's length, a stamped element count.
    ///
    /// The runtime guard is the other constructor and it proves what it
    /// claims; this one asserts. `reason` says on what, and is the whole point
    /// of the constructor being separate: a claim nobody can name is a claim
    /// nobody checked.
    pub fn assume_static(reason: &'static str) -> Self {
        Self { reason }
    }

    /// What the claim rests on.
    pub fn reason(self) -> &'static str {
        self.reason
    }
}

/// What the abort block calls when the index is out of range.
///
/// A function and its arguments rather than a closure, for the reason
/// [`crate::alloc::NullAbort`] takes that shape: the abort is one call and an
/// `unreachable`, and taking it as data keeps this module free of the caller's
/// error type.
pub struct IndexAbort<'ctx, 'a> {
    /// The function the abort block calls.
    pub panic_fn: FunctionValue<'ctx>,
    /// Its arguments — typically the offending index and the length.
    pub args: &'a [BasicMetadataValueEnum<'ctx>],
}

/// The names the emitted guard carries.
pub struct IndexGuardLabels<'a> {
    /// Names the `icmp uge idx, len`.
    pub compare: &'a str,
    /// The block the out-of-range path branches to.
    pub abort_block: &'a str,
    /// The block execution continues in.
    pub ok_block: &'a str,
    /// Names the call inside the abort block.
    pub abort_call: &'a str,
}

/// An address together with the type it holds.
///
/// An LLVM pointer carries no pointee type, so nothing about `store v, ptr`
/// says whether `v` is what that slot holds — storing an `i8` into a slot laid
/// out `{ i1, i8 }` is well-formed IR that writes one byte at the field's base
/// and leaves the rest as it was. Nothing refuses it, nothing faults, and the
/// program answers wrongly: the costliest way to be wrong, because only a test
/// that reads the value back can see it.
///
/// Every address computation in this builder already knows the type it lands
/// on — it needed it to compute the offset. Carrying that answer forward, in
/// the value, is what lets [`FnBuilder::store_at`] and [`FnBuilder::load_at`]
/// check instead of trust. The caller never restates the type, so the two
/// cannot disagree.
#[derive(Debug, Clone, Copy)]
pub struct Addr<'ctx> {
    ptr: PointerValue<'ctx>,
    holds: BasicTypeEnum<'ctx>,
}

impl<'ctx> Addr<'ctx> {
    /// Assert that `ptr` addresses a `holds` — for a pointer this builder did
    /// not compute: a function parameter, a global, a value returned by a call.
    ///
    /// Named `assume` because that is what it is. Every address this builder
    /// *does* compute comes back as an [`Addr`] already, so reaching for this
    /// is a claim about a pointer whose provenance is elsewhere, and the claim
    /// is the caller's.
    pub fn assume(ptr: PointerValue<'ctx>, holds: BasicTypeEnum<'ctx>) -> Self {
        Self { ptr, holds }
    }

    /// The raw pointer — for handing to a call, storing as a value, or
    /// comparing. Reading *through* it goes through [`FnBuilder::load_at`].
    pub fn ptr(self) -> PointerValue<'ctx> {
        self.ptr
    }

    /// The type this address holds.
    pub fn holds(self) -> BasicTypeEnum<'ctx> {
        self.holds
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
        self.require_open_block(TERMINATED_GEP)?;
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
        self.require_open_block(TERMINATED_GEP)?;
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

    /// The address of field `index` of `struct_ty` at `base`, carrying the type
    /// that field holds.
    ///
    /// The struct type is in hand to compute the offset, so it can also say
    /// what lands there — which is the whole difference between this and
    /// [`Self::struct_gep`]: the answer travels with the address instead of
    /// being restated at the store.
    ///
    /// # Errors
    /// [`IrError::IllegalArgument`] when `index` names no field; otherwise
    /// propagates the GEP's error.
    pub fn field_addr(
        &self,
        struct_ty: StructType<'ctx>,
        base: PointerValue<'ctx>,
        index: u32,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        let holds = struct_ty
            .get_field_type_at_index(index)
            .ok_or_else(|| IrError::illegal_argument(FIELD_ADDR_INDEX, index.to_string()))?;
        let ptr = self.struct_gep(struct_ty, base, index, name)?;
        Ok(Addr::assume(ptr, holds))
    }

    /// Constrain `idx` to `[0, len)` and hand back the evidence.
    ///
    /// One **unsigned** compare covers both ends: a negative index sign-extended
    /// to the pointer width reads as a huge unsigned value and fails `uge` just
    /// as a too-large positive one does. The out-of-range path ends in
    /// `unreachable`, so on every path a caller can observe the index is in
    /// range — which is exactly what [`InBounds`] then lets it claim to LLVM.
    ///
    /// A condition that folds to a constant false guards nothing: emitting it
    /// costs two blocks, a branch and a call on a path no execution takes, and
    /// splits the block the caller was mid-way through. The evidence is handed
    /// back all the same, because a compare that cannot be true is a proof.
    ///
    /// The builder is left where execution continues. The returned branch is
    /// the caller's to annotate — a branch-weight profile is a decision about
    /// what is hot, which this module has no view on.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the block is already terminated, or the builder
    /// is not inside a function.
    pub fn guard_index(
        &self,
        idx: IntValue<'ctx>,
        len: IntValue<'ctx>,
        labels: IndexGuardLabels<'_>,
        on_out_of_range: IndexAbort<'ctx, '_>,
    ) -> IrResult<(InBounds, Option<InstructionValue<'ctx>>)> {
        let bad = self.int_compare(IntPredicate::UGE, idx, len, labels.compare)?;
        if bad.is_const() && bad.get_zero_extended_constant() == Some(0) {
            return Ok((
                InBounds {
                    reason: "the range compare folded to a constant false",
                },
                None,
            ));
        }
        let function = self.current_function()?;
        let abort_bb = self.append_in(function, labels.abort_block);
        let ok_bb = self.append_in(function, labels.ok_block);
        let br = self.cond_br(bad, abort_bb, ok_bb)?;

        self.position(abort_bb);
        self.call(
            on_out_of_range.panic_fn,
            on_out_of_range.args,
            labels.abort_call,
        )?;
        self.unreachable()?;

        self.position(ok_bb);
        Ok((
            InBounds {
                reason: "a runtime compare made the out-of-range path unreachable",
            },
            Some(br),
        ))
    }

    /// The address of element `idx`, carrying the element type — and taking
    /// the in-bounds evidence rather than propagating an obligation.
    ///
    /// Not `unsafe`, and that is the change: the obligation used to travel as a
    /// paragraph beside an `unsafe` block, with nothing tying the paragraph to
    /// the guard it named. [`InBounds`] is that tie. `proof` is unused in the
    /// body on purpose — its whole job is to have been produced.
    ///
    /// # Errors
    /// Propagates [`Self::element_gep`]'s error.
    pub fn element_addr(
        &self,
        shape: ElemGep<'ctx>,
        ptr: PointerValue<'ctx>,
        idx: IntValue<'ctx>,
        proof: InBounds,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        let _ = proof;
        // SAFETY: `proof` is the in-bounds obligation, discharged by its
        // holder — either a runtime compare whose out-of-range path ends in
        // `unreachable`, or a bound settled before emission and named at the
        // site that claimed it.
        let p = unsafe { self.element_gep(shape, ptr, idx, name)? };
        Ok(Addr::assume(p, shape.element_type()))
    }

    /// A slot inside the header a buffer carries immediately before its
    /// payload pointer.
    ///
    /// `header_bytes` is how wide that header is and `offset` is negative,
    /// measured back from the payload. The pair is **checked**: an offset that
    /// is not inside the declared header is refused, which is what makes this
    /// safe where [`Self::byte_addr`] is not. The obligation stops being a
    /// paragraph — a buffer that carries an `N`-byte header has those `N`
    /// bytes, so an offset within them is inside the allocation by
    /// construction, and the only way to be wrong is to name an offset outside
    /// it. That is now a refusal rather than a read of whatever precedes the
    /// buffer.
    ///
    /// # Errors
    /// [`IrError::IllegalArgument`] when `offset` is not in `[-header_bytes,
    /// 0)`; otherwise propagates the GEP's error.
    pub fn header_slot(
        &self,
        payload: PointerValue<'ctx>,
        header_bytes: u64,
        offset: i64,
        holds: BasicTypeEnum<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        let inside = offset < 0 && offset.unsigned_abs() <= header_bytes;
        if !inside {
            return Err(IrError::illegal_argument(
                HEADER_SLOT_OFFSET,
                format!("offset {offset} is not inside a {header_bytes}-byte header"),
            ));
        }
        let off = self.const_i64(offset);
        // SAFETY: the offset was just checked to lie inside the header the
        // buffer carries immediately before `payload`, so the computed address
        // is within the same allocation — the `inbounds` obligation `byte_gep`
        // carries. It computes an address and dereferences nothing.
        Ok(unsafe { self.byte_addr(payload, off, holds, name)? })
    }

    /// The payload pointer of a buffer whose allocation begins `header_bytes`
    /// earlier — the forward step [`Self::header_slot`] measures back from.
    ///
    /// # Errors
    /// Propagates the GEP's error.
    pub fn payload_past_header(
        &self,
        base: PointerValue<'ctx>,
        header_bytes: u64,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        let off = self.const_i64(header_bytes as i64);
        // SAFETY: the allocation is `header_bytes + payload` long, so stepping
        // over the header lands on its first payload byte — inside the same
        // allocation, which is `byte_gep`'s obligation.
        Ok(unsafe { self.byte_gep(base, off, name)? })
    }

    /// A byte-granular offset from `base`, landing on a `holds`.
    ///
    /// `holds` is the caller's, because a byte offset is exactly the case
    /// where nothing in the arithmetic says what is there — an object header,
    /// a payload past a prefix. Naming it at the one site that knows is what
    /// lets every read and write through the returned address be checked.
    ///
    /// # Safety
    /// The in-bounds obligation of [`Self::byte_gep`], unchanged.
    ///
    /// # Errors
    /// Propagates [`Self::byte_gep`]'s error.
    pub unsafe fn byte_addr(
        &self,
        base: PointerValue<'ctx>,
        offset: IntValue<'ctx>,
        holds: BasicTypeEnum<'ctx>,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        // SAFETY: the caller's in-bounds obligation, propagated by this fn
        // being `unsafe`.
        let p = unsafe { self.byte_gep(base, offset, name)? };
        Ok(Addr::assume(p, holds))
    }

    /// [`Self::element_gep`] without the `inbounds` claim — the address of an
    /// element the caller may not dereference.
    ///
    /// Its one use is an address computed to be *hinted at* rather than read:
    /// a prefetch names a line the program may never touch, and an index that
    /// runs past the allocation makes the prefetch a hardware no-op. Claiming
    /// `inbounds` there would let LLVM assume the index is in range and fold
    /// against that assumption — including deleting a bounds check the program
    /// still needs, turning a clean trap into a wrong read.
    ///
    /// Not `unsafe`, and that is the point: with no in-bounds obligation there
    /// is nothing for a caller to get wrong.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the block is already terminated.
    pub fn element_gep_unchecked(
        &self,
        shape: ElemGep<'ctx>,
        ptr: PointerValue<'ctx>,
        idx: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        // SAFETY: forming the address is exactly what the caller is entitled
        // to do here. Without `inbounds`, `getelementptr` is defined for any
        // offset — the constraint is on *dereferencing* the result, and the one
        // consumer of this address hands it to a prefetch, which reads nothing.
        match shape {
            ElemGep::Inline(arr) => {
                let zero = self.ctx.i32_type().const_zero();
                unsafe { self.gep(arr, ptr, &[zero, idx], name) }
            }
            ElemGep::Flat(elem) => unsafe { self.gep(elem, ptr, &[idx], name) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ElemGep;
    use crate::builder::{FnBuilder, IrError};
    use inkwell::context::Context;
    use inkwell::types::BasicType;
    use inkwell::AddressSpace;

    /// The shared refcount header size, mirrored here as a bare literal
    /// because the language-agnostic L0 kernel cannot depend on
    /// `axle_common`. The SSOT is `axle_common::limits::SHARED_HEADER_SIZE`
    /// (= 16), read by the codegen-side `shared_strong_field` accessor that
    /// drives `byte_gep`; this test locks the byte-offset arithmetic the
    /// accessor emits through the kernel.
    const SHARED_HEADER_SIZE: i64 = 16;

    /// A `void(ptr)` definition, positioned at its entry block, with a
    /// `FnBuilder` over it and the incoming pointer param as the GEP base.
    /// Everything a GEP test needs; the closure receives `(fb, base)`.
    macro_rules! with_fn_builder {
        ($ctx:ident, $module:ident, $builder:ident, $fb:ident, $base:ident, $body:block) => {{
            let $ctx = Context::create();
            let $module = $ctx.create_module("t");
            let $builder = $ctx.create_builder();
            let ptr = $ctx.ptr_type(AddressSpace::default());
            let f = $module.add_function("f", $ctx.void_type().fn_type(&[ptr.into()], false), None);
            let entry = $ctx.append_basic_block(f, "entry");
            $builder.position_at_end(entry);
            let $fb = FnBuilder::new(&$ctx, &$builder);
            let $base = f
                .get_nth_param(0)
                .expect("f has one pointer param")
                .into_pointer_value();
            $body
        }};
    }

    /// The shared refcount header is exactly 16 bytes laid out
    /// `[ strong: u32 | weak: u32 | size: u64 ]` immediately before the user
    /// pointer, so the three header fields sit at byte offsets -16 / -12 / -8
    /// from it. This locks the numeric contract the `shared_*_field` accessors
    /// transcribe: a change to `SHARED_HEADER_SIZE` or the layout reddens here.
    #[test]
    fn test_byte_gep_shared_header_fields_use_exact_negative_offsets() {
        assert_eq!(SHARED_HEADER_SIZE, 16, "the header is 16 bytes");
        let strong_off = -SHARED_HEADER_SIZE; // header + 0
        let weak_off = -SHARED_HEADER_SIZE + 4; // header + 4 (after strong u32)
        let size_off = -SHARED_HEADER_SIZE + 8; // header + 8 (after weak u32)
        assert_eq!(
            (strong_off, weak_off, size_off),
            (-16, -12, -8),
            "the -16 / -12 / -8 header field offsets are the frozen contract"
        );
        with_fn_builder!(ctx, module, builder, fb, base, {
            for off in [strong_off, weak_off, size_off] {
                let o = fb.const_i64(off);
                // SAFETY: test-only; `base` is a live entry-block param, the
                // offset is a byte-granular address computation, nothing is
                // dereferenced.
                unsafe { fb.byte_gep(base, o, "hdr").expect("byte_gep emits") };
            }
            let ir = module.print_to_string().to_string();
            assert!(
                ir.contains("getelementptr inbounds i8"),
                "byte GEP strides i8; got:\n{ir}"
            );
            for needle in ["i64 -16", "i64 -12", "i64 -8"] {
                assert!(
                    ir.contains(needle),
                    "missing header offset {needle}; got:\n{ir}"
                );
            }
        });
    }

    /// A zero byte offset is the identity step and prints `i64 0` — the
    /// boundary case (a header field at offset 0, i.e. the user pointer
    /// itself).
    #[test]
    fn test_byte_gep_zero_offset_prints_i64_zero() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let o = fb.const_i64(0);
            // SAFETY: test-only address computation, nothing dereferenced.
            unsafe { fb.byte_gep(base, o, "z").expect("byte_gep emits") };
            let ir = module.print_to_string().to_string();
            assert!(ir.contains("i64 0"), "zero offset prints i64 0; got:\n{ir}");
        });
    }

    /// The inline `[N x T]` shape emits the C/clang `[0, i]` two-index GEP on
    /// the array type — index 0 steps over the array, `i` selects the element.
    #[test]
    fn test_element_gep_inline_emits_two_index_array_gep() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let arr = ctx.i32_type().array_type(4);
            let idx = fb.const_i64(2);
            // SAFETY: test-only; the caller-bounds obligation is vacuous on a
            // constant in-range index, nothing is dereferenced.
            unsafe {
                fb.element_gep(ElemGep::Inline(arr), base, idx, "el")
                    .expect("emits")
            };
            let ir = module.print_to_string().to_string();
            assert!(
                ir.contains("[4 x i32]"),
                "inline GEP walks the array type; got:\n{ir}"
            );
            assert!(
                ir.contains("i32 0, i64 2"),
                "two indices [0, 2]; got:\n{ir}"
            );
        });
    }

    /// The flat `T` shape emits the single-index `[i]` GEP striding by the
    /// element type — the heap-buffer addressing form.
    #[test]
    fn test_element_gep_flat_emits_single_index_element_gep() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let idx = fb.const_i64(3);
            // SAFETY: test-only in-range constant index, nothing dereferenced.
            unsafe {
                fb.element_gep(ElemGep::Flat(ctx.i32_type().into()), base, idx, "el")
                    .expect("emits")
            };
            let ir = module.print_to_string().to_string();
            assert!(
                ir.contains("getelementptr inbounds i32"),
                "flat GEP strides i32; got:\n{ir}"
            );
            assert!(ir.contains("i64 3"), "single index 3; got:\n{ir}");
            assert!(
                !ir.contains("[4 x i32]"),
                "flat shape is not an array GEP; got:\n{ir}"
            );
        });
    }

    /// A valid field index emits the safe `[0, index]` struct GEP.
    #[test]
    fn test_struct_gep_valid_index_emits_field_gep() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let ptr = ctx.ptr_type(AddressSpace::default());
            let i32_ty = ctx.i32_type();
            let s = ctx.struct_type(&[i32_ty.into(), i32_ty.into(), ptr.into()], false);
            fb.struct_gep(s, base, 1, "fld").expect("valid field index");
            let ir = module.print_to_string().to_string();
            assert!(
                ir.contains("i32 0, i32 1"),
                "field GEP is [0, 1]; got:\n{ir}"
            );
        });
    }

    /// A field index past the struct's field count is a structural violation,
    /// surfaced as `IrError::Shape` — not a panic, not silently-wrong IR.
    #[test]
    fn test_struct_gep_out_of_range_index_is_shape_error() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let i32_ty = ctx.i32_type();
            let s = ctx.struct_type(&[i32_ty.into(), i32_ty.into()], false);
            let r = fb.struct_gep(s, base, 9, "oob");
            assert!(
                matches!(r, Err(IrError::Shape { invariant: m, .. })
                    if m.contains("field index out of range")),
                "out-of-range struct index must be a Shape error, got {r:?}"
            );
        });
    }

    /// `struct_gep` on a non-struct pointee is a structural violation, surfaced
    /// as `IrError::Shape` naming the wrong pointee.
    #[test]
    fn test_struct_gep_non_struct_pointee_is_shape_error() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let r = fb.struct_gep(ctx.i32_type(), base, 0, "bad");
            assert!(
                matches!(r, Err(IrError::Shape { invariant: m, .. })
                    if m.contains("pointee is not a struct")),
                "non-struct pointee must be a Shape error, got {r:?}"
            );
        });
    }

    /// A GEP on an already-terminated block is refused with `IrError::Shape`
    /// in every build profile — a second address computation after the
    /// terminator would produce IR only `verify()` catches downstream.
    #[test]
    fn test_byte_gep_on_terminated_block_is_shape_error() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            builder
                .build_return(None)
                .expect("terminate the entry block");
            let o = fb.const_i64(-16);
            // SAFETY: test-only; the call is expected to fail the position
            // guard before emitting anything.
            let r = unsafe { fb.byte_gep(base, o, "x") };
            assert!(
                matches!(r, Err(IrError::Shape { .. })),
                "a GEP on a terminated block must be a Shape error, got {r:?}"
            );
        });
    }

    /// `gep` (no `inbounds`) emits a plain `getelementptr` for an address the
    /// caller cannot prove stays in the allocation — the deliberate contrast
    /// to `gep_in_bounds`.
    #[test]
    fn test_gep_without_inbounds_omits_the_inbounds_keyword() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            let idx = fb.const_i64(1);
            // SAFETY: test-only address computation, nothing dereferenced.
            unsafe { fb.gep(ctx.i32_type(), base, &[idx], "g").expect("emits") };
            let ir = module.print_to_string().to_string();
            assert!(ir.contains("getelementptr"), "a GEP is emitted; got:\n{ir}");
            assert!(
                !ir.contains("inbounds"),
                "the non-inbounds form omits inbounds; got:\n{ir}"
            );
        });
    }

    /// `ElemGep::pointee` returns the array type for the inline shape and the
    /// element type for the flat shape; `is_inline` distinguishes them for a
    /// GEP CSE cache key.
    #[test]
    fn test_elem_gep_pointee_and_is_inline_report_the_shape() {
        let ctx = Context::create();
        let arr = ctx.i32_type().array_type(4);
        let inline = ElemGep::Inline(arr);
        assert!(inline.is_inline(), "inline shape reports is_inline");
        assert_eq!(
            inline.pointee(),
            arr.as_basic_type_enum(),
            "inline pointee is the array type"
        );
        let flat = ElemGep::Flat(ctx.i32_type().into());
        assert!(!flat.is_inline(), "flat shape is not inline");
        assert_eq!(
            flat.pointee(),
            ctx.i32_type().as_basic_type_enum(),
            "flat pointee is the element type"
        );
    }

    // The production `shared_{strong,weak,size}_field` accessors must emit a
    // GEP at EXACTLY the byte offset the centralized `axle_common::limits`
    // constant names — the layout↔accessor contract the runtime `Header` is
    // also tied to. A drift here (accessor vs const) is a silent
    // wrong-counter address; this locks the two together against the real
    // SSOT (not a mirrored literal).
    fn header_offset_in_ir(ir: &str, name: &str) -> Option<i64> {
        // Match `getelementptr inbounds i8, ptr %x, i64 <off>` feeding a value
        // named `<name>`, extracting the signed byte offset.
        ir.lines()
            .find(|l| l.contains(name) && l.contains("getelementptr"))
            .and_then(|l| l.rsplit("i64 ").next())
            .and_then(|tail| tail.split(|c: char| !c.is_ascii_digit() && c != '-').next())
            .and_then(|n| n.parse::<i64>().ok())
    }

    #[test]
    fn test_shared_strong_field_uses_common_strong_offset() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            fb.shared_strong_field(base, "strong").expect("emits");
            let ir = module.print_to_string().to_string();
            assert_eq!(
                header_offset_in_ir(&ir, "strong"),
                Some(axle_common::limits::SHARED_STRONG_OFFSET),
                "strong accessor must GEP at SHARED_STRONG_OFFSET (-16)"
            );
        });
    }

    #[test]
    fn test_shared_weak_field_uses_common_weak_offset() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            fb.shared_weak_field(base, "weak").expect("emits");
            let ir = module.print_to_string().to_string();
            assert_eq!(
                header_offset_in_ir(&ir, "weak"),
                Some(axle_common::limits::SHARED_WEAK_OFFSET),
                "weak accessor must GEP at SHARED_WEAK_OFFSET (-12)"
            );
        });
    }

    #[test]
    fn test_shared_size_field_uses_common_size_offset() {
        with_fn_builder!(ctx, module, builder, fb, base, {
            fb.shared_size_field(base, "size").expect("emits");
            let ir = module.print_to_string().to_string();
            assert_eq!(
                header_offset_in_ir(&ir, "size"),
                Some(axle_common::limits::SHARED_SIZE_OFFSET),
                "size accessor must GEP at SHARED_SIZE_OFFSET (-8)"
            );
        });
    }

    // The three accessors address DISTINCT, non-overlapping words — never the
    // same offset (which would alias two counters onto one slot).
    #[test]
    fn test_shared_header_accessors_address_distinct_offsets() {
        use axle_common::limits::{SHARED_SIZE_OFFSET, SHARED_STRONG_OFFSET, SHARED_WEAK_OFFSET};
        let offs = [SHARED_STRONG_OFFSET, SHARED_WEAK_OFFSET, SHARED_SIZE_OFFSET];
        for i in 0..offs.len() {
            for j in (i + 1)..offs.len() {
                assert_ne!(offs[i], offs[j], "header field offsets must be distinct");
            }
        }
        // strong before weak before size, 4 bytes apart then 4 more.
        assert_eq!(SHARED_WEAK_OFFSET - SHARED_STRONG_OFFSET, 4);
        assert_eq!(SHARED_SIZE_OFFSET - SHARED_WEAK_OFFSET, 4);
    }
}
