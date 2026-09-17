//! The memory ops: what reads a slot, what writes one, and what addresses it.
//!
//! Split from [`super::ops`], which holds the arithmetic, the comparisons and
//! the control-flow ops. The line is what the operation *touches*: everything
//! here names a location, and the checks that come with it — a store refuses a
//! value of the wrong shape for the field, an entry alloca lands in the entry
//! block whatever the builder's position — are checks about locations.
//!
//! Entry: a positioned builder. Exit: the instruction, or the typed refusal
//! naming the invariant it would have broken.

use super::sealed::Wraps;
use super::{
    expect_int, expect_int_type, expect_ptr, expect_ptr_type, typed, Addr, Cond, FnBuilder, Global,
    Instruction, Int, IrError, IrResult, Pointer, Repr, StructRepr, TypedAs, Value,
};
use crate::attributes::claimable_align;
use crate::globals;

/// A typed load was asked of an address that does not hold an integer. Named
/// against the *address*: it is the thing that was wrong, and the value would
/// have been loaded anyway before a downcast could say so.
const ADDR_HOLDS_NO_INT: &str = "load_int_at: the address does not hold an integer";
/// The same for a pointer. See [`ADDR_HOLDS_NO_INT`].
const ADDR_HOLDS_NO_PTR: &str = "load_ptr_at: the address does not hold a pointer";

/// The three ways [`FnBuilder::alloca_in_entry`] cannot find an entry block to
/// place the slot in. Each is a caller that has not positioned the builder
/// inside a function — a fault in the call, not in the assembled IR, which is
/// why they are returned as [`IrError::IllegalArgument`] rather than as a shape
/// violation: the fix is at the call site and nowhere else.
const ALLOCA_NO_BLOCK: &str = "alloca_in_entry: no block is positioned";
/// See [`ALLOCA_NO_BLOCK`].
const ALLOCA_NO_PARENT_FN: &str = "alloca_in_entry: positioned block has no parent function";
/// See [`ALLOCA_NO_BLOCK`].
const ALLOCA_NO_ENTRY: &str = "alloca_in_entry: function has no entry block";
/// See [`FnBuilder::store_at`].
const STORE_AT_TYPE: &str = "store_at: the value is not what the address holds";
/// A struct GEP whose pointee is not a struct: there is no field to reach and
/// no type to carry, so the call is refused rather than emitted.
const STRUCT_GEP_POINTEE: &str = "struct_gep: the pointee is not a struct";
/// A struct GEP whose index names no field — out of range, or a struct still
/// opaque, which declares none.
const STRUCT_GEP_INDEX: &str = "struct_gep: the struct declares no field at that index";

/// The two ways [`FnBuilder::load_unaligned`] cannot state its own alignment.
/// A constant-folded load has no instruction to annotate, and a refused
/// `set_alignment` means the value is not a load at all — either way the
/// emitted load would silently keep the natural alignment it does not have,
/// which is the failure this returns rather than ignores.
const LOAD_NOT_AN_INSTRUCTION: &str =
    "load_unaligned: the load folded to a value, not an instruction";
/// See [`LOAD_NOT_AN_INSTRUCTION`].
const LOAD_ALIGNMENT_REFUSED: &str = "load_unaligned: the emitted instruction refused an alignment";
/// [`FnBuilder::store_unaligned`]'s mirror of [`LOAD_ALIGNMENT_REFUSED`]. A
/// store is always an instruction, so there is no folded case to name.
const STORE_ALIGNMENT_REFUSED: &str =
    "store_unaligned: the emitted instruction refused an alignment";
/// A load or store refused the alignment [`claimable_align`] narrowed it to —
/// a power of two no larger than the one LLVM had just given it, so a refusal
/// means the instruction is not the load or store it was emitted as.
const ALIGNMENT_CAP_REFUSED: &str = "load/store: the instruction refused a narrower alignment";

/// Narrow the alignment LLVM derived from `inst`'s type to what the storage
/// behind any address is guaranteed to have — see [`claimable_align`].
fn cap_alignment(inst: Instruction<'_>) -> IrResult<()> {
    let Ok(natural) = inst.llvm().get_alignment() else {
        return Ok(());
    };
    let claimable = claimable_align(natural);
    if claimable < natural {
        inst.llvm()
            .set_alignment(claimable)
            .map_err(|_| IrError::shape(ALIGNMENT_CAP_REFUSED))?;
    }
    Ok(())
}

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Store `value` at `ptr`. Returns the store instruction.
    ///
    /// The store claims the value type's alignment, capped at what allocated
    /// storage guarantees ([`claimable_align`]).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn store(
        &self,
        ptr: Pointer<'ctx>,
        value: impl Into<Value<'ctx>>,
    ) -> IrResult<Instruction<'ctx>> {
        let inst: Instruction<'ctx> =
            self.emit(|b| b.build_store(ptr.llvm(), value.into().llvm()))?;
        cap_alignment(inst)?;
        Ok(inst)
    }

    /// Load what `addr` holds.
    ///
    /// The type is the address's, never the caller's, so a read cannot ask for
    /// a width the slot does not have — which `load` cannot refuse, since the
    /// pointer it takes says nothing about its pointee.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn load_at(&self, addr: Addr<'ctx>, name: &str) -> IrResult<Value<'ctx>> {
        self.load(addr.holds(), addr.ptr(), name)
    }

    /// Store `value` at `ptr` with **no alignment guarantee** — the write
    /// half of [`Self::load_unaligned`], and byte alignment for the same
    /// reason: the natural alignment is a promise about the address, and an
    /// address computed as a byte offset into a buffer does not make it.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the emitted store refuses the alignment;
    /// otherwise propagates an inkwell
    /// [`BuilderError`](inkwell::builder::BuilderError).
    pub fn store_unaligned(
        &self,
        ptr: Pointer<'ctx>,
        value: impl Into<Value<'ctx>>,
    ) -> IrResult<Instruction<'ctx>> {
        let inst: Instruction<'ctx> =
            self.emit(|b| b.build_store(ptr.llvm(), value.into().llvm()))?;
        inst.llvm()
            .set_alignment(1)
            .map_err(|_| IrError::shape(STORE_ALIGNMENT_REFUSED))?;
        Ok(inst)
    }

    /// Load what `addr` holds, as an integer.
    ///
    /// The address already carries its pointee type, so the shape of what
    /// comes back is settled before the load is emitted. Answering the union
    /// and letting the caller downcast asks the same question twice, and puts
    /// the invariant in a string at each of the sites that ask.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when `addr` does not hold an integer — reported
    /// against the *address*, which is the thing that was wrong, rather than
    /// against a value that was loaded anyway. Otherwise propagates an
    /// inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn load_int_at(&self, addr: Addr<'ctx>, name: &str) -> IrResult<Int<'ctx>> {
        expect_int_type(addr.holds(), ADDR_HOLDS_NO_INT)?;
        expect_int(self.load_at(addr, name)?, ADDR_HOLDS_NO_INT)
    }

    /// Load what `addr` holds, as a pointer. See [`Self::load_int_at`].
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when `addr` does not hold a pointer; otherwise
    /// propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn load_ptr_at(&self, addr: Addr<'ctx>, name: &str) -> IrResult<Pointer<'ctx>> {
        expect_ptr_type(addr.holds(), ADDR_HOLDS_NO_PTR)?;
        expect_ptr(self.load_at(addr, name)?, ADDR_HOLDS_NO_PTR)
    }

    /// Store `value` at `addr` — refused when it is not what the address holds.
    ///
    /// The refusal is the point, and it is a refusal rather than an adaptation:
    /// a caller holding a value of another shape has a conversion to emit, and
    /// which conversion that is, is a decision about the language. The kernel
    /// guards the shape; it does not decide the meaning.
    ///
    /// # Errors
    /// [`IrError::IllegalArgument`] when `value` is not of the address's type;
    /// otherwise propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn store_at(
        &self,
        addr: Addr<'ctx>,
        value: impl Into<Value<'ctx>>,
    ) -> IrResult<Instruction<'ctx>> {
        let value = value.into();
        let got = value.repr();
        if got != addr.holds() {
            return Err(IrError::illegal_argument(
                STORE_AT_TYPE,
                format!(
                    "the address holds {}, the value is {}",
                    addr.holds().llvm(),
                    got.llvm()
                ),
            ));
        }
        self.store(addr.ptr(), value)
    }

    /// Store `value` into field `index` of `struct_ty` at `base` — checked
    /// against the type that field is declared to hold.
    ///
    /// The check is the whole reason this exists beside [`Self::store`]. A
    /// pointer carries no pointee type, so storing an `i8` into a slot the
    /// struct declares as `{ i1, i8 }` is well-formed IR: it writes one byte at
    /// the field's base and leaves the rest of it holding whatever was there.
    /// LLVM refuses nothing, nothing faults, and the program answers wrongly —
    /// which is the costliest way to be wrong, because only a test that reads
    /// the value back can see it.
    ///
    /// The struct type is already in hand to do the GEP, so the field can be
    /// asked what it expects. A caller that has a value of a different shape
    /// has a conversion to emit first, and that conversion is a decision about
    /// the language, which is why this refuses rather than adapts.
    ///
    /// # Errors
    /// [`IrError::IllegalArgument`] when `index` names no field, or when
    /// `value` is not of the field's type; otherwise propagates the GEP's
    /// error.
    pub fn store_field(
        &self,
        struct_ty: StructRepr<'ctx>,
        base: Pointer<'ctx>,
        index: u32,
        value: impl Into<Value<'ctx>>,
        name: &str,
    ) -> IrResult<Instruction<'ctx>> {
        self.store_at(self.struct_gep(struct_ty, base, index, name)?, value)
    }

    /// Stack-allocate a `ty` slot named `name` at the top of the function's
    /// **entry** block. This builder's own insertion point is untouched —
    /// the alloca is emitted on a detached builder, so the caller resumes
    /// exactly where it stood, mid-block or not (see
    /// [`with_position_at_top_of`](Self::with_position_at_top_of)).
    ///
    /// Every alloca must live in the entry block so `mem2reg` can promote it
    /// and a loop body does not re-allocate a fresh slot per iteration (stack
    /// overflow after ~60k iterations). Routing alloca emission through this
    /// method makes the wrong-block hazard unreachable — the caller never
    /// names a block, so it cannot emit into a loop body by mistake.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) if no block is positioned or the function has no
    /// entry block; propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError) from the alloca.
    pub fn alloca_in_entry(
        &self,
        ty: impl Into<Repr<'ctx>>,
        name: &str,
    ) -> IrResult<Pointer<'ctx>> {
        let unpositioned = |what| {
            IrError::illegal_argument(what, "the builder is not positioned inside a function")
        };

        let block = self
            .insert_block()
            .ok_or_else(|| unpositioned(ALLOCA_NO_BLOCK))?;
        let function = block
            .parent()
            .ok_or_else(|| unpositioned(ALLOCA_NO_PARENT_FN))?;
        let entry = self
            .entry_block(function)
            .map_err(|_| unpositioned(ALLOCA_NO_ENTRY))?;

        let ty = ty.into();
        self.with_position_at_top_of(entry, |fb| fb.alloca(ty, name))
    }

    /// An entry-block slot that carries the type it was allocated at.
    ///
    /// The [`Addr`] twin of [`Self::alloca_in_entry`]. Pairing the pointer with
    /// its pointee is not a claim here but a fact: the type in the answer *is*
    /// the type the allocation was made at, so [`Self::load_at`] and
    /// [`Self::store_at`] cannot read the slot at a width it was never sized
    /// for — which opaque pointers otherwise hide from LLVM and from
    /// `verify()`.
    ///
    /// # Errors
    /// Propagates [`Self::alloca_in_entry`]'s.
    pub fn slot_in_entry(&self, ty: impl Into<Repr<'ctx>>, name: &str) -> IrResult<Addr<'ctx>> {
        let holds = ty.into();
        Ok(Addr::assume(self.alloca_in_entry(holds, name)?, holds))
    }

    /// Load a `pointee_ty` value from `ptr`. Plain load — callers that
    /// need TBAA / `!align` / `!noundef` metadata use the codegen-side
    /// `typed_load` instead (it reads codegen state the kernel can't see).
    ///
    /// The load claims the pointee type's alignment, capped at what allocated
    /// storage guarantees ([`claimable_align`]).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn load<T: TypedAs<'ctx>>(
        &self,
        pointee_ty: T,
        ptr: Pointer<'ctx>,
        name: &str,
    ) -> IrResult<T::Value> {
        let loaded: Value<'ctx> =
            self.emit(|b| b.build_load(pointee_ty.into().llvm(), ptr.llvm(), name))?;
        if let Some(inst) = loaded.instruction() {
            cap_alignment(inst)?;
        }
        typed::at::<T>(loaded)
    }

    /// Load a `pointee_ty` value from an address with **no alignment
    /// guarantee** — byte alignment, which every address satisfies.
    ///
    /// A plain [`Self::load`] carries the pointee type's natural alignment, and
    /// that is a promise about the address, not a description of it: reading a
    /// 64-bit word from an arbitrary byte offset into a buffer is legal only as
    /// an unaligned load. On the targets Axle emits for, the instruction is the
    /// same; what differs is that the optimiser may no longer assume the low
    /// bits are clear, and no sanitiser reports a violation that is not one.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the emitted value is not an instruction the
    /// alignment can be set on; otherwise propagates an inkwell
    /// [`BuilderError`](inkwell::builder::BuilderError).
    pub fn load_unaligned<T: TypedAs<'ctx>>(
        &self,
        pointee_ty: T,
        ptr: Pointer<'ctx>,
        name: &str,
    ) -> IrResult<T::Value> {
        let loaded: Value<'ctx> =
            self.emit(|b| b.build_load(pointee_ty.into().llvm(), ptr.llvm(), name))?;
        let inst = loaded
            .instruction()
            .ok_or_else(|| IrError::shape(LOAD_NOT_AN_INSTRUCTION))?;
        inst.llvm()
            .set_alignment(1)
            .map_err(|_| IrError::shape(LOAD_ALIGNMENT_REFUSED))?;
        typed::at::<T>(loaded)
    }

    /// GEP the `index`-th field of a `pointee_ty` aggregate at `ptr`
    /// (the safe, in-bounds struct GEP — general pointer arithmetic
    /// stays behind `unsafe` in codegen).
    ///
    /// Answers an [`Addr`]: reaching a field is the moment its type is known,
    /// since the index had to be resolved against the struct to compute the
    /// offset at all. A bare pointer threw that away and left every caller to
    /// restate the field type at its `load` — a restatement nothing checks,
    /// and one that reads the wrong width in silence under opaque pointers.
    ///
    /// # Errors
    /// [`IrError::IllegalArgument`] when the pointee is not a struct, or names
    /// no field at `index` (an opaque struct included, having none). Both are
    /// the *call* being wrong rather than the emitted module, which is what
    /// points a reader at the caller. Any other cause keeps its original
    /// [`BuilderError`](inkwell::builder::BuilderError).
    pub fn struct_gep(
        &self,
        pointee_ty: impl Into<Repr<'ctx>>,
        ptr: Pointer<'ctx>,
        index: u32,
        name: &str,
    ) -> IrResult<Addr<'ctx>> {
        let Some(st) = pointee_ty.into().as_struct() else {
            return Err(IrError::illegal_argument(
                STRUCT_GEP_POINTEE,
                name.to_string(),
            ));
        };
        // Asked before the GEP rather than translated from inkwell's error
        // code afterwards: the field type is the answer being carried
        // forward, so its absence *is* the refusal.
        let field = st
            .field(index)
            .ok_or_else(|| IrError::illegal_argument(STRUCT_GEP_INDEX, index.to_string()))?;
        let addr = self.emit(|b| b.build_struct_gep(st.llvm(), ptr.llvm(), index, name))?;
        Ok(Addr::assume(addr, field))
    }

    /// `memset(dest, val, size)` with `dest` aligned to `align` bytes, capped
    /// at [`claimable_align`].
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn memset(
        &self,
        dest: Pointer<'ctx>,
        align: u32,
        val: Int<'ctx>,
        size: Int<'ctx>,
    ) -> IrResult<Pointer<'ctx>> {
        let align = claimable_align(align);
        self.emit(|b| b.build_memset(dest.llvm(), align, val.llvm(), size.llvm()))
    }

    /// `memcpy(dest, src, size)` with the given source/destination byte
    /// alignments, each capped at [`claimable_align`].
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn memcpy(
        &self,
        dest: Pointer<'ctx>,
        dest_align: u32,
        src: Pointer<'ctx>,
        src_align: u32,
        size: Int<'ctx>,
    ) -> IrResult<Pointer<'ctx>> {
        let (dest_align, src_align) = (claimable_align(dest_align), claimable_align(src_align));
        self.emit(|b| b.build_memcpy(dest.llvm(), dest_align, src.llvm(), src_align, size.llvm()))
    }

    /// `memmove(dest, src, size)` with the given source/destination byte
    /// alignments, each capped at [`claimable_align`]. Unlike
    /// [`Self::memcpy`], `dest` and `src` may overlap — `@llvm.memmove` has no
    /// no-overlap precondition.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn memmove(
        &self,
        dest: Pointer<'ctx>,
        dest_align: u32,
        src: Pointer<'ctx>,
        src_align: u32,
        size: Int<'ctx>,
    ) -> IrResult<Pointer<'ctx>> {
        let (dest_align, src_align) = (claimable_align(dest_align), claimable_align(src_align));
        self.emit(|b| b.build_memmove(dest.llvm(), dest_align, src.llvm(), src_align, size.llvm()))
    }

    /// Intern `text` as a global string constant, returning its global.
    ///
    /// Content-addressed by construction
    /// ([`define_content_addressed`](crate::module::define_content_addressed) sets the
    /// same three attributes): a C string is read, never compared by address,
    /// so every one of them wants the linker to fold equal contents. Leaving
    /// that to the caller is how one call site got it and the other did not.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn global_string_ptr(&self, text: &str, name: &str) -> IrResult<Global<'ctx>> {
        let global: Global<'ctx> = self.emit(|b| b.build_global_string_ptr(text, name))?;
        globals::mark_content_addressed(global.llvm());
        Ok(global)
    }

    /// `true` when `ptr` is null (`ptr == null`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn is_null(&self, ptr: Pointer<'ctx>, name: &str) -> IrResult<Cond<'ctx>> {
        self.emit(|b| b.build_is_null(ptr.llvm(), name))
    }

    /// `true` when `ptr` is non-null (`ptr != null`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn is_not_null(&self, ptr: Pointer<'ctx>, name: &str) -> IrResult<Cond<'ctx>> {
        self.emit(|b| b.build_is_not_null(ptr.llvm(), name))
    }
}
