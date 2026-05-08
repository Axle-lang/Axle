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
    pub(crate) fn opaque_ptr_type(&self) -> inkwell::types::PointerType<'ctx> {
        self.context.ptr_type(inkwell::AddressSpace::default())
    }

    /// The canonical placeholder value for `HirType::Unit`. Unit is
    /// size-1 at the HIR level (to keep expression slots populated),
    /// so any site that needs "a zero of Unit" uses an `i8 0`.
    pub(crate) fn unit_placeholder(&self) -> inkwell::values::BasicValueEnum<'ctx> {
        self.context.i8_type().const_zero().into()
    }

    /// LLVM `i1` constant for a bool literal.
    pub(crate) fn const_bool(&self, b: bool) -> inkwell::values::IntValue<'ctx> {
        self.context.bool_type().const_int(b as u64, false)
    }

    /// LLVM `i32 0` — the first GEP index on array / struct address
    /// computations.
    pub(crate) fn const_i32_zero(&self) -> inkwell::values::IntValue<'ctx> {
        self.context.i32_type().const_zero()
    }

    /// Extract the basic value returned by a runtime / user call,
    /// escalating to `CodegenError::Internal(msg)` when the callee
    /// actually returned `void`.
    pub(crate) fn call_basic_value(
        &self,
        site: inkwell::values::CallSiteValue<'ctx>,
        msg: impl Into<String>,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        site.try_as_basic_value()
            .left()
            .ok_or_else(|| internal_err(msg))
    }
}
