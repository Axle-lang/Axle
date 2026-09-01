//! Small LLVM-shape helpers on `ProgramCodegen`. Centralises the
//! per-type constants (i1 / i32 zero / unit placeholder / opaque
//! pointer) so call sites read `cg.opaque_ptr_type()` instead of
//! threading `cg.context.ptr_type(AddressSpace::default())`
//! through every emit path.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::metadata::align_md;
use crate::hir_codegen::optimization::metadata::noundef_md;
use crate::hir_codegen::optimization::metadata::range_md;
use axle_codegen_kernel::{expect_int, expect_ptr, Addr};
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValue, BasicValueEnum, PointerValue};

/// Pointer-shape downcast for `BasicValueEnum`. Replaces the
/// open-coded `match v { PointerValue(p) => p, _ => Err(...) }`
/// pattern that recurred at refcount / free / FFI-string sites.
/// The `site` argument is folded into the diagnostic so the
/// invariant-violation surfaces the exact origin of the
/// non-pointer load.
pub(in crate::hir_codegen) trait BasicValueExt<'ctx> {
    fn expect_pointer(self, site: &'static str) -> Result<PointerValue<'ctx>, CodegenError>;
}

impl<'ctx> BasicValueExt<'ctx> for BasicValueEnum<'ctx> {
    fn expect_pointer(self, site: &'static str) -> Result<PointerValue<'ctx>, CodegenError> {
        match self {
            BasicValueEnum::PointerValue(p) => Ok(p),
            _ => Err(internal_err(msg::expected_pointer_at(
                site,
                self.get_type(),
            ))),
        }
    }
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// An [`axle_codegen_kernel::FnBuilder`] over this codegen's context
    /// and builder — the L0 IR-assembly carrier. Lowerers acquire one
    /// for a burst of block / branch / φ plumbing (`cg.ir().append(…)`)
    /// and re-acquire it after any `&mut self` step (e.g. lowering a
    /// sub-expression). The kernel never reads the HIR — deciding *what*
    /// to emit stays here.
    pub(in crate::hir_codegen) fn ir(&self) -> axle_codegen_kernel::FnBuilder<'ctx, '_> {
        axle_codegen_kernel::FnBuilder::new(self.context, &self.mcg.builder)
    }

    /// Lower `expr` and read it as an `IntValue`. Names the intent of
    /// the many arithmetic / comparison / index sites whose operand is
    /// statically an integer (sema has already type-checked it), and is
    /// the single place to turn a would-be `into_int_value` panic into a
    /// typed error should that ever be required.
    pub(in crate::hir_codegen) fn lower_int(
        &mut self,
        expr: &axle_hir::HirExpr,
    ) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
        Ok(expect_int(
            self.lower_expr(expr)?,
            "lower_int: operand is statically an integer",
        )?)
    }

    /// Lower `expr` and read it as a `PointerValue`. Companion to
    /// [`Self::lower_int`] for the sites whose operand is statically a
    /// pointer.
    pub(in crate::hir_codegen) fn lower_ptr(
        &mut self,
        expr: &axle_hir::HirExpr,
    ) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
        Ok(expect_ptr(
            self.lower_expr(expr)?,
            "lower_ptr: operand is statically a pointer",
        )?)
    }

    /// The default opaque LLVM pointer type (`ptr` in textual IR).
    /// Centralises the `self.context.ptr_type(AddressSpace::default())`
    /// chain so every site that just wants "a pointer" reads the same.
    pub(in crate::hir_codegen) fn opaque_ptr_type(&self) -> inkwell::types::PointerType<'ctx> {
        self.context.ptr_type(inkwell::AddressSpace::default())
    }

    /// `undef` of an LLVM return type, for the unwind path's
    /// `return undef` propagation. The match is exhaustive so a new
    /// `BasicTypeEnum` variant breaks the build here rather than being
    /// silently handled. A scalable-vector return (ARM SVE) errors: no
    /// Axle function produces one, and emitting `undef` of it would make
    /// the unwind path depend on an unsupported target — a loud
    /// `internal_err` beats a silent `undef`.
    pub(in crate::hir_codegen) fn undef_of(
        &self,
        ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        use inkwell::types::BasicTypeEnum as T;
        Ok(match ty {
            T::IntType(t) => t.get_undef().into(),
            T::FloatType(t) => t.get_undef().into(),
            T::PointerType(t) => t.get_undef().into(),
            T::ArrayType(t) => t.get_undef().into(),
            T::StructType(t) => t.get_undef().into(),
            T::VectorType(t) => t.get_undef().into(),
            T::ScalableVectorType(_) => {
                return Err(internal_err(msg::UNWIND_SCALABLE_VECTOR_RETURN))
            }
        })
    }

    /// The canonical placeholder value for `HirType::Unit`. Unit is
    /// size-1 at the HIR level (to keep expression slots populated),
    /// so any site that needs "a zero of Unit" uses an `i8 0`.
    pub(in crate::hir_codegen) fn unit_placeholder(&self) -> BasicValueEnum<'ctx> {
        self.context.i8_type().const_zero().into()
    }

    /// LLVM `i1` constant for a bool literal. Delegates to the kernel.
    pub(in crate::hir_codegen) fn const_bool(&self, b: bool) -> inkwell::values::IntValue<'ctx> {
        self.ir().const_bool(b)
    }

    /// Extract the basic value returned by a runtime / user call,
    /// escalating to `CodegenError::Internal(msg)` when the callee
    /// actually returned `void`.
    pub(in crate::hir_codegen) fn call_basic_value(
        &self,
        site: inkwell::values::CallSiteValue<'ctx>,
        msg: impl Into<String>,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        call_site_basic(site).ok_or_else(|| internal_err(msg))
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
        ptr: PointerValue<'ctx>,
        align: u32,
        byte: inkwell::values::IntValue<'ctx>,
        len: inkwell::values::IntValue<'ctx>,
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
        dst: PointerValue<'ctx>,
        dst_align: u32,
        src: PointerValue<'ctx>,
        src_align: u32,
        len: inkwell::values::IntValue<'ctx>,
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
        dst: PointerValue<'ctx>,
        dst_align: u32,
        src: PointerValue<'ctx>,
        src_align: u32,
        len: inkwell::values::IntValue<'ctx>,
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
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let loaded = self.ir().load_at(addr, label)?;
        self.mcg.tbaa.attach_load(self.context, loaded, hir_ty)?;
        if let Some(inst) = loaded.as_instruction_value() {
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
                noundef_md::attach(self.context, inst)?;
            }
            if let Some(align) = loaded_pointer_alignment(hir_ty) {
                align_md::attach(self.context, inst, align)?;
            }
        }
        range_md::attach_for_hir_load(self.context, loaded, hir_ty)?;
        Ok(loaded)
    }

    /// `build_store(ptr, value) + tbaa.attach_store(hir_ty)` in
    /// one call. Returns the freshly-built `InstructionValue` so
    /// callers can track it for DSE / post-store metadata as needed.
    pub(in crate::hir_codegen) fn typed_store(
        &mut self,
        addr: Addr<'ctx>,
        value: BasicValueEnum<'ctx>,
        hir_ty: &axle_hir::HirType,
    ) -> Result<inkwell::values::InstructionValue<'ctx>, CodegenError> {
        let inst = self.ir().store_at(addr, value)?;
        self.mcg.tbaa.attach_store(self.context, inst, hir_ty)?;
        Ok(inst)
    }
}

/// Whether the loaded value is a scalar (int / float / pointer) —
/// the only shapes for which `!noundef` is sound. An aggregate
/// (`StructValue` / `ArrayValue` / `VectorValue`) loaded by value
/// carries `undef` padding bytes, so asserting the whole value is
/// defined would be UB.
fn is_scalar_load(loaded: BasicValueEnum<'_>) -> bool {
    matches!(
        loaded,
        BasicValueEnum::IntValue(_)
            | BasicValueEnum::FloatValue(_)
            | BasicValueEnum::PointerValue(_)
    )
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
            Some(axle_common::abi::PTR_ALIGN_BYTES)
        }
        // A `T | null` over a pointer inner lowers to a nullable `ptr` (8-byte
        // aligned); over a value primitive it lowers to a tagged `{ i1, T }`
        // struct — and `!align` on a struct load is rejected by the LLVM
        // verifier — so only the pointer-inner nullable earns the pointer
        // alignment. The tagged form falls through to `None`. The predicate is
        // the same one `HirTypeMapper` reads to pick the representation.
        Nullable(inner) if !inner.is_tagged_nullable_inner() => {
            Some(axle_common::abi::PTR_ALIGN_BYTES)
        }
        _ => None,
    }
}

/// Reduce a [`CallSiteValue::try_as_basic_value`] to
/// `Option<BasicValueEnum>` — `Some(v)` when the callee returned a
/// non-void basic value, `None` when it returned `void`.
///
/// Replaces the inkwell-0.6 `Either::left()` shorthand. inkwell 0.9
/// returns a [`ValueKind`] enum; centralising the match keeps every
/// codegen site reading "did this call produce a value?" the same
/// way.
pub(in crate::hir_codegen) fn call_site_basic(
    site: inkwell::values::CallSiteValue,
) -> Option<BasicValueEnum> {
    use inkwell::values::ValueKind;
    match site.try_as_basic_value() {
        ValueKind::Basic(v) => Some(v),
        ValueKind::Instruction(_) => None,
    }
}

/// Reduce an [`InstructionValue::get_operand`] result to
/// `Option<BasicValueEnum>` — `Some(v)` when the operand is a value,
/// `None` when it's a basic block (used by branch / phi instructions
/// that we never inspect this way). inkwell 0.9 swapped the
/// `Either<BasicValueEnum, BasicBlock>` shape for an `Operand` enum.
pub(in crate::hir_codegen) fn operand_value(
    op: inkwell::values::Operand,
) -> Option<BasicValueEnum> {
    match op {
        inkwell::values::Operand::Value(v) => Some(v),
        inkwell::values::Operand::Block(_) => None,
    }
}
