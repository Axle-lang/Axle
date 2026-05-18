//! Small LLVM-shape helpers on `ProgramCodegen`. Centralises the
//! per-type constants (i1 / i32 zero / unit placeholder / opaque
//! pointer) so call sites read `cg.opaque_ptr_type()` instead of
//! threading `cg.context.ptr_type(AddressSpace::default())`
//! through every emit path.

use super::ProgramCodegen;
use crate::error::{internal_err, CodegenError};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// The default opaque LLVM pointer type (`ptr` in textual IR).
    /// Centralises the `self.context.ptr_type(AddressSpace::default())`
    /// chain so every site that just wants "a pointer" reads the same.
    pub(in crate::hir_codegen) fn opaque_ptr_type(&self) -> inkwell::types::PointerType<'ctx> {
        self.context.ptr_type(inkwell::AddressSpace::default())
    }

    /// The canonical placeholder value for `HirType::Unit`. Unit is
    /// size-1 at the HIR level (to keep expression slots populated),
    /// so any site that needs "a zero of Unit" uses an `i8 0`.
    pub(in crate::hir_codegen) fn unit_placeholder(&self) -> inkwell::values::BasicValueEnum<'ctx> {
        self.context.i8_type().const_zero().into()
    }

    /// LLVM `i1` constant for a bool literal.
    pub(in crate::hir_codegen) fn const_bool(&self, b: bool) -> inkwell::values::IntValue<'ctx> {
        self.context.bool_type().const_int(b as u64, false)
    }

    /// LLVM `i32 0` — the first GEP index on array / struct address
    /// computations.
    pub(in crate::hir_codegen) fn const_i32_zero(&self) -> inkwell::values::IntValue<'ctx> {
        self.context.i32_type().const_zero()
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

    /// `build_load(ty, ptr, label) + tbaa.attach_load(hir_ty)` in one
    /// call. Callers that need richer per-load metadata
    /// (`nonnull_md::attach_to_load_value`, `range_md::attach_for_hir_load`)
    /// chain those after the returned value at the call site.
    pub(in crate::hir_codegen) fn typed_load(
        &mut self,
        ty: inkwell::types::BasicTypeEnum<'ctx>,
        ptr: inkwell::values::PointerValue<'ctx>,
        hir_ty: &axle_hir::HirType,
        label: &str,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        let loaded = self.mcg.builder.build_load(ty, ptr, label)?;
        self.mcg.tbaa.attach_load(self.context, loaded, hir_ty);
        Ok(loaded)
    }

    /// `build_store(ptr, value) + tbaa.attach_store(hir_ty)` in one
    /// call. Returns the freshly-built `InstructionValue` so callers
    /// can track it for DSE / post-store metadata as needed.
    pub(in crate::hir_codegen) fn typed_store(
        &mut self,
        ptr: inkwell::values::PointerValue<'ctx>,
        value: inkwell::values::BasicValueEnum<'ctx>,
        hir_ty: &axle_hir::HirType,
    ) -> Result<inkwell::values::InstructionValue<'ctx>, CodegenError> {
        let inst = self.mcg.builder.build_store(ptr, value)?;
        self.mcg.tbaa.attach_store(self.context, inst, hir_ty);
        Ok(inst)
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
) -> Option<inkwell::values::BasicValueEnum> {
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
) -> Option<inkwell::values::BasicValueEnum> {
    match op {
        inkwell::values::Operand::Value(v) => Some(v),
        inkwell::values::Operand::Block(_) => None,
    }
}
