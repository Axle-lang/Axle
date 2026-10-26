//! Small LLVM-shape helpers on `ProgramCodegen` — the `i1` constant, the unit
//! placeholder, the address representation, and the typed load / store that
//! stamp what an HIR type implies — in the spelling a lowerer holding a
//! carrier reaches for, so an emit path names what it wants rather than how
//! LLVM builds it.
//!
//! Every door here is fallible through the carrier it drives, and that refusal
//! is the carrier's — `CodegenError` maps it once, for the whole family. A door
//! that can refuse for a reason of its own says so on its own doc.

use axle_codegen_kernel::annotate::{MdBuilder, ProvenAlignment};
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

    /// Lower `expr` and read it as an `Int`, for the sites whose operand sema
    /// typed as an integer.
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
            msg::LOWER_INT_OPERAND_IS_STATICALLY_AN_INTEGER,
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
            msg::LOWER_PTR_OPERAND_IS_STATICALLY_A_POINTER,
        )?)
    }

    /// The address representation (`ptr` in textual IR), for a site holding
    /// the carrier. The address space is the kernel's to choose.
    pub(in crate::hir_codegen) fn pointer_type(&self) -> PointerRepr<'ctx> {
        self.types().pointer()
    }

    /// `undef` of an LLVM return type, for the unwind path's `return undef`.
    ///
    /// A scalable-vector return (ARM SVE) is refused: its element count is only
    /// known at run time, no Axle function produces one, and answering would tie
    /// the unwind path to a target this back end does not support.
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

    /// The `i1` constant of a `bool` literal.
    pub(in crate::hir_codegen) fn const_bool(&self, b: bool) -> Cond<'ctx> {
        self.ir().const_bool(b)
    }

    /// The value a call returned; `CodegenError::Internal` when the callee
    /// returned `void`.
    pub(in crate::hir_codegen) fn call_basic_value(
        &self,
        site: CallSite<'ctx>,
        msg: impl Into<String>,
    ) -> Result<Value<'ctx>, CodegenError> {
        downcast::call_site_basic(site).ok_or_else(|| internal_err(msg))
    }

    /// `memset` through a buffer, with the value caches it invalidates. The
    /// invalidation is a property of the operation (a bulk write moves the
    /// contents behind every cached load), so it lives here, where no new writer
    /// can forget it. Only `invalidate_loads_through_buffer`, not the full
    /// clear: the buffer's identity is unchanged, so the pointer caches stay.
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
    /// A load plus every piece of metadata the **HIR type alone** implies:
    /// `!tbaa`, `!noundef`, `!align` and the `!range` of a type whose storage is
    /// narrower than its representation (`range_md::attach_for_hir_load`).
    /// Callers holding a *stamped* per-node fact (`nonnull_md::attach_from_stamp`,
    /// `invariant_md`) chain it after the returned value.
    ///
    /// The range lives here so a `Char` field, array element and trait-object
    /// read state one bound: it is a property of how the language stores the
    /// type, not of the reading site.
    ///
    /// `!align` fires only when the **loaded value** is a pointer whose kind
    /// proves an alignment (`HirType::loaded_pointer_alignment`); LLVM's
    /// verifier rejects it on other loads, and stating it lets transitive
    /// GEPs and loads see the alignment without the allocation site.
    ///
    /// The width is the address's, never a second answer beside it: a caller
    /// restating the type could restate it wrongly and read the wrong bytes with
    /// nothing refused. `hir_ty` describes the *Axle* type, for the TBAA tag and
    /// the `!range`.
    pub(in crate::hir_codegen) fn typed_load(
        &mut self,
        addr: Addr<'ctx>,
        hir_ty: &axle_hir::HirType,
        label: &str,
    ) -> Result<Value<'ctx>, CodegenError> {
        self.load_with(addr, hir_ty, label, AliasTag::FromType)
    }

    /// [`Self::typed_load`] under an explicit [`AliasTag`]. Under
    /// [`AliasTag::None`] the type says how wide the value is and nothing else:
    /// not that another type cannot touch these bytes, nor the alignment, the
    /// initialisation or the range. Each is a claim about storage a raw pointer
    /// may point anywhere in (a `bool` read out of a `malloc` buffer is a byte,
    /// not a `[0, 2)` to fold against), so they are made together or not at all.
    ///
    /// [`AliasTag::Aligned`] is the one claim a raw access may still make, about
    /// the *address*: the load states the alignment sema proved and nothing
    /// else, narrowed again through [`ProvenAlignment::claim`] so a stamp cannot
    /// reach LLVM as an alignment no allocator returns.
    pub(in crate::hir_codegen) fn load_with(
        &mut self,
        addr: Addr<'ctx>,
        hir_ty: &axle_hir::HirType,
        label: &str,
        tag: AliasTag,
    ) -> Result<Value<'ctx>, CodegenError> {
        match tag {
            AliasTag::Aligned(a) => {
                let proven = ProvenAlignment::claim(a.bytes())?;
                return Ok(self
                    .ir()
                    .load_aligned_to(addr.holds(), addr.ptr(), proven, label)?);
            }
            AliasTag::None => {
                return Ok(self.ir().load_unaligned(addr.holds(), addr.ptr(), label)?)
            }
            AliasTag::FromType => {}
        }
        let loaded = self.ir().load_at(addr, label)?;
        self.mcg.tbaa.attach_load(loaded, hir_ty)?;
        if let Some(inst) = loaded.instruction() {
            // `!noundef` asserts no bit of the loaded value is `undef`. Sound for
            // scalars (init-at-decl stores the whole value) but NOT for an
            // aggregate loaded by value, whose padding bytes are genuinely `undef`.
            if is_scalar_load(loaded) {
                noundef_md::attach(self.md(), inst)?;
            }
            // The alignment of the **loaded** pointer, read off the type — the
            // fact lives on `HirType` once and codegen states it rather than
            // re-deriving which kinds earn it. Only a `Shared` handle carries
            // one; the type states why for every other kind.
            if let Some(align) = hir_ty.loaded_pointer_alignment() {
                align_md::attach(self.md(), inst, align.bytes())?;
            }
        }
        range_md::attach_for_hir_load(self.md(), loaded, hir_ty)?;
        Ok(loaded)
    }

    /// A store carrying the `!tbaa` tag `hir_ty` implies. The returned
    /// instruction is for callers that attach further metadata.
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
    /// natural-alignment claim, and under [`AliasTag::Aligned`] the proven
    /// alignment alone — see [`Self::load_with`].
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
            AliasTag::Aligned(a) => {
                let proven = ProvenAlignment::claim(a.bytes())?;
                Ok(self.ir().store_aligned_to(addr.ptr(), value, proven)?)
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
