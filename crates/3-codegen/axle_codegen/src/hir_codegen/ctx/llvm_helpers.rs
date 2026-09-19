//! Small LLVM-shape helpers on `ProgramCodegen` — the `i1` constant, the unit
//! placeholder, the address representation, and the typed load / store that
//! stamp what an HIR type implies — in the spelling a lowerer holding a
//! carrier reaches for, so an emit path names what it wants rather than how
//! LLVM builds it.

use axle_common::abi;

use axle_codegen_kernel::annotate::MdBuilder;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Addr, CallSite, Cond, FnBuilder, Instruction, Int, Pointer, Value};
use axle_codegen_kernel::types::{PointerRepr, Repr};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::metadata::tbaa::AliasTag;
use crate::hir_codegen::optimization::metadata::{align_md, noundef_md, range_md};

/// A value read as a pointer, refused with a diagnostic naming the `site` and
/// the representation actually found.
///
/// Beside `downcast::expect_ptr`, whose refusal carries only the invariant
/// string: a refcount / free / FFI-string site handed a non-pointer wants the
/// type it got, which is what tells a sema↔codegen drift from a lowering bug.
pub(in crate::hir_codegen) trait ExpectPointer<'ctx> {
    fn expect_pointer(self, site: &'static str) -> Result<Pointer<'ctx>, CodegenError>;
}

impl<'ctx> ExpectPointer<'ctx> for Value<'ctx> {
    fn expect_pointer(self, site: &'static str) -> Result<Pointer<'ctx>, CodegenError> {
        self.as_pointer()
            .ok_or_else(|| internal_err(msg::expected_pointer_at(site, self.repr())))
    }
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// An [`FnBuilder`] over this codegen's context
    /// and builder — the L0 IR-assembly carrier. Lowerers acquire one
    /// for a burst of block / branch / φ plumbing (`cg.ir().append(…)`)
    /// and re-acquire it after any `&mut self` step (e.g. lowering a
    /// sub-expression). The kernel never reads the HIR — deciding *what*
    /// to emit stays here.
    pub(in crate::hir_codegen) fn ir(&self) -> FnBuilder<'ctx, '_> {
        self.mcg.builder.ir()
    }

    /// An [`MdBuilder`] over this codegen's context — the
    /// carrier the metadata stampers take instead of a bare `&Context`.
    ///
    /// Separate from [`Self::ir`] because a stamp needs no builder: it annotates
    /// an instruction that already exists, and several stampers run where no
    /// block is open at all.
    pub(in crate::hir_codegen) fn md(&self) -> MdBuilder<'ctx> {
        MdBuilder::new(self.context)
    }

    /// Lower a `bool`-typed HIR expression as a predicate.
    ///
    /// The one door from the HIR into `Cond`, so the assumption it rests on —
    /// sema typed the expression `bool`, the mapper made that an `i1` — is
    /// stated once here instead of at each `if`, loop and guard.
    ///
    /// # Errors
    /// Propagates the lowering's, and the integer downcast's when the operand
    /// is not an integer at all.
    pub(in crate::hir_codegen) fn lower_cond(
        &mut self,
        expr: &axle_hir::HirExpr,
    ) -> Result<Cond<'ctx>, CodegenError> {
        Ok(Cond::assume(self.lower_int(expr)?))
    }

    /// Lower `expr` and read it as an `Int`. Names the intent of the many
    /// arithmetic / comparison / index sites whose operand is statically an
    /// integer, sema having type-checked it.
    ///
    /// # Errors
    /// Propagates the lowering's, and the downcast's when the operand is not an
    /// integer at all.
    pub(in crate::hir_codegen) fn lower_int(
        &mut self,
        expr: &axle_hir::HirExpr,
    ) -> Result<Int<'ctx>, CodegenError> {
        Ok(downcast::expect_int(
            self.lower_expr(expr)?,
            "lower_int: operand is statically an integer",
        )?)
    }

    /// Lower `expr` and read it as a `Pointer`. Companion to
    /// [`Self::lower_int`] for the sites whose operand is statically a
    /// pointer.
    pub(in crate::hir_codegen) fn lower_ptr(
        &mut self,
        expr: &axle_hir::HirExpr,
    ) -> Result<Pointer<'ctx>, CodegenError> {
        Ok(downcast::expect_ptr(
            self.lower_expr(expr)?,
            "lower_ptr: operand is statically a pointer",
        )?)
    }

    /// The address representation (`ptr` in textual IR), for a site holding
    /// the carrier. The address space is the kernel's to choose.
    pub(in crate::hir_codegen) fn pointer_type(&self) -> PointerRepr<'ctx> {
        self.types().pointer()
    }

    /// `undef` of an LLVM return type, for the unwind path's `return undef`
    /// propagation.
    ///
    /// A scalable-vector return (ARM SVE) is refused rather than answered: its
    /// element count is not known until the program runs, so there is no
    /// statically sized undefined value to return. No Axle function produces
    /// one, and emitting an `undef` of it would make the unwind path depend on
    /// a target this back end does not support — a loud refusal beats a silent
    /// value.
    pub(in crate::hir_codegen) fn undef_of(
        &self,
        ty: Repr<'ctx>,
    ) -> Result<Value<'ctx>, CodegenError> {
        self.ir()
            .undef_of(ty)
            .map_err(|_| internal_err(msg::UNWIND_SCALABLE_VECTOR_RETURN))
    }

    /// The canonical placeholder value for `HirType::Unit`. Unit is
    /// size-1 at the HIR level (to keep expression slots populated),
    /// so any site that needs "a zero of Unit" uses an `i8 0`.
    pub(in crate::hir_codegen) fn unit_placeholder(&self) -> Value<'ctx> {
        self.ir().const_byte(0).into()
    }

    /// LLVM `i1` constant for a bool literal. Delegates to the kernel.
    pub(in crate::hir_codegen) fn const_bool(&self, b: bool) -> Cond<'ctx> {
        self.ir().const_bool(b)
    }

    /// Extract the basic value returned by a runtime / user call,
    /// escalating to `CodegenError::Internal(msg)` when the callee
    /// actually returned `void`.
    pub(in crate::hir_codegen) fn call_basic_value(
        &self,
        site: CallSite<'ctx>,
        msg: impl Into<String>,
    ) -> Result<Value<'ctx>, CodegenError> {
        downcast::call_site_basic(site).ok_or_else(|| internal_err(msg))
    }

    /// `memset` through a buffer, with the value caches it invalidates.
    ///
    /// The invalidation is here rather than at the call sites because it is a
    /// property of the operation: a bulk write moves the contents behind every
    /// load already cached through that memory. Nine of the ten memory writers
    /// in codegen did not invalidate — one did, and the rest were a duty each
    /// new writer would have had to remember. A wrapper cannot be forgotten
    /// the way a duty can.
    ///
    /// `invalidate_loads_through_buffer` and not the full clear: the buffer's
    /// SSA identity does not change, only its contents, so the *pointer*
    /// caches stay live and a later `arr[i]` still skips reloading the slot.
    ///
    /// # Errors
    /// Propagates the kernel's builder error.
    pub(in crate::hir_codegen) fn memset_buffer(
        &mut self,
        ptr: Pointer<'ctx>,
        align: u32,
        byte: Int<'ctx>,
        len: Int<'ctx>,
    ) -> Result<(), CodegenError> {
        self.ir().memset(ptr, align, byte, len)?;
        self.invalidate_loads_through_buffer();
        Ok(())
    }

    /// `memmove` within or between buffers, with the value caches it
    /// invalidates — see [`Self::memset_buffer`].
    ///
    /// # Errors
    /// Propagates the kernel's builder error.
    pub(in crate::hir_codegen) fn memmove_buffer(
        &mut self,
        dst: Pointer<'ctx>,
        dst_align: u32,
        src: Pointer<'ctx>,
        src_align: u32,
        len: Int<'ctx>,
    ) -> Result<(), CodegenError> {
        self.ir().memmove(dst, dst_align, src, src_align, len)?;
        self.invalidate_loads_through_buffer();
        Ok(())
    }

    /// `memcpy` into a buffer, with the value caches it invalidates — see
    /// [`Self::memset_buffer`].
    ///
    /// # Errors
    /// Propagates the kernel's builder error.
    pub(in crate::hir_codegen) fn memcpy_buffer(
        &mut self,
        dst: Pointer<'ctx>,
        dst_align: u32,
        src: Pointer<'ctx>,
        src_align: u32,
        len: Int<'ctx>,
    ) -> Result<(), CodegenError> {
        self.ir().memcpy(dst, dst_align, src, src_align, len)?;
        self.invalidate_loads_through_buffer();
        Ok(())
    }
    /// `build_load(ty, ptr, label)` plus every piece of load metadata
    /// the **HIR type alone** implies: `!tbaa`, `!noundef`, `!align`,
    /// and the `!range` of a type whose storage is narrower than its
    /// representation (`range_md::attach_for_hir_load`). Callers that
    /// hold a *stamped* per-node fact rather than a type-level one
    /// (`nonnull_md::attach_from_stamp`, `invariant_md`) chain it after
    /// the returned value at the call site.
    ///
    /// The type-implied range lives here rather than at each reader so
    /// a `Char` field, a `Char` array element and a `Char` read through
    /// a trait object all state the same bound — the fact is a property
    /// of how the language stores the type, not of which site read it.
    ///
    /// `!align` fires only when the **loaded value** is a pointer
    /// (Axle's heap / arena / borrow / nullable / string types) —
    /// LLVM's verifier rejects `!align` on non-pointer loads
    /// because the metadata describes the alignment of the loaded
    /// pointer, not the load instruction itself. Stamping it on
    /// every pointer-typed load lets transitive GEP / loads see
    /// the alignment without re-deriving from the original
    /// allocation site.
    ///
    /// The width is the address's, never a second answer handed in beside it:
    /// a pointer says nothing about its pointee, so a caller that restated the
    /// type could restate it wrongly and read the wrong bytes with nothing
    /// refused. `hir_ty` stays, and describes something else — which *Axle*
    /// type the load carries, for the TBAA tag and the `!range` it implies.
    pub(in crate::hir_codegen) fn typed_load(
        &mut self,
        addr: Addr<'ctx>,
        hir_ty: &axle_hir::HirType,
        label: &str,
    ) -> Result<Value<'ctx>, CodegenError> {
        self.load_with(addr, hir_ty, label, AliasTag::FromType)
    }

    /// [`Self::typed_load`] under an explicit [`AliasTag`]. Under
    /// [`AliasTag::None`] the type says how wide the value is and nothing
    /// else: not that an access of another type cannot touch these bytes, not
    /// that the address is naturally aligned, not that the bytes are
    /// initialised, and not what range they hold. Every one of those is a
    /// claim about storage the program reached through a raw pointer, which is
    /// the one address it may point at anything — a `bool` read out of a
    /// `malloc` buffer is a byte, not a `[0, 2)` the optimiser may fold
    /// against. They are made together or not at all.
    ///
    /// # Errors
    /// Propagates the kernel's builder error.
    pub(in crate::hir_codegen) fn load_with(
        &mut self,
        addr: Addr<'ctx>,
        hir_ty: &axle_hir::HirType,
        label: &str,
        tag: AliasTag,
    ) -> Result<Value<'ctx>, CodegenError> {
        if matches!(tag, AliasTag::None) {
            return Ok(self.ir().load_unaligned(addr.holds(), addr.ptr(), label)?);
        }
        let loaded = self.ir().load_at(addr, label)?;
        self.mcg.tbaa.attach_load(loaded, hir_ty)?;
        if let Some(inst) = loaded.instruction() {
            // `!noundef` asserts no bit of the loaded value is `undef`.
            // Sound for scalars (int / float / pointer): Axle enforces
            // init-at-decl, so the whole scalar was stored before this
            // read. NOT sound for an aggregate loaded by value — a
            // struct / fixed-array / tuple element reached here when
            // indexing e.g. `Tuple[]` or `T[N][]` (see
            // `array_elem_storage_type` → `HirTypeMapper::map`), and
            // its inter-field padding bytes are genuinely `undef`. A
            // blanket `!noundef` on such a load is UB; restrict it to
            // the scalar shapes where the assertion holds.
            if is_scalar_load(loaded) {
                noundef_md::attach(self.md(), inst)?;
            }
            if let Some(align) = loaded_pointer_alignment(hir_ty) {
                align_md::attach(self.md(), inst, align)?;
            }
        }
        range_md::attach_for_hir_load(self.md(), loaded, hir_ty)?;
        Ok(loaded)
    }

    /// `build_store(ptr, value) + tbaa.attach_store(hir_ty)` in
    /// one call. Returns the freshly-built `Instruction` so
    /// callers can track it for DSE / post-store metadata as needed.
    pub(in crate::hir_codegen) fn typed_store(
        &mut self,
        addr: Addr<'ctx>,
        value: Value<'ctx>,
        hir_ty: &axle_hir::HirType,
    ) -> Result<Instruction<'ctx>, CodegenError> {
        self.store_with(addr, value, hir_ty, AliasTag::FromType)
    }

    /// [`Self::typed_store`] under an explicit [`AliasTag`]: under
    /// [`AliasTag::None`] the same store, carrying neither an alias tag nor a
    /// natural-alignment claim.
    ///
    /// # Errors
    /// Propagates the kernel's builder error.
    pub(in crate::hir_codegen) fn store_with(
        &mut self,
        addr: Addr<'ctx>,
        value: Value<'ctx>,
        hir_ty: &axle_hir::HirType,
        tag: AliasTag,
    ) -> Result<Instruction<'ctx>, CodegenError> {
        match tag {
            AliasTag::FromType => {
                let inst = self.ir().store_at(addr, value)?;
                self.mcg.tbaa.attach_store(inst, hir_ty)?;
                Ok(inst)
            }
            AliasTag::None => Ok(self.ir().store_unaligned(addr.ptr(), value)?),
        }
    }
}

/// Whether the loaded value is a scalar (int / float / pointer) —
/// the only shapes for which `!noundef` is sound. An aggregate
/// (`StructValue` / `ArrayValue` / `VectorValue`) loaded by value
/// carries `undef` padding bytes, so asserting the whole value is
/// defined would be UB.
fn is_scalar_load(loaded: Value<'_>) -> bool {
    loaded.as_int().is_some() || loaded.as_float().is_some() || loaded.as_pointer().is_some()
}

/// Alignment guarantee on the **loaded value** when `hir_ty` is
/// itself a pointer kind. Returns `None` for primitive scalars and
/// aggregates : `!align` metadata is rejected by LLVM's verifier
/// on those loads (it annotates the alignment of the loaded
/// pointer, not the load instruction).
///
/// All Axle heap / arena / borrow / nullable / string pointers
/// lower to LLVM `ptr` which is 8-byte aligned on every 64-bit
/// target. Stamping it explicitly lets transitive GEP / loads see
/// the alignment without re-deriving from the original allocation.
fn loaded_pointer_alignment(ty: &axle_hir::HirType) -> Option<u32> {
    use axle_hir::HirType::*;

    match ty {
        HeapOwned(_) | HeapShared(_) | ArenaRef(_, _) | Borrow(_) | String => {
            Some(abi::PTR_ALIGN_BYTES)
        }
        // A `T | null` over a pointer inner lowers to a nullable `ptr` (8-byte
        // aligned); over a value primitive it lowers to a tagged `{ i1, T }`
        // struct — and `!align` on a struct load is rejected by the LLVM
        // verifier — so only the pointer-inner nullable earns the pointer
        // alignment. The tagged form falls through to `None`. The predicate is
        // the same one `HirTypeMapper` reads to pick the representation.
        Nullable(inner) if !inner.is_tagged_nullable_inner() => Some(abi::PTR_ALIGN_BYTES),
        _ => None,
    }
}
