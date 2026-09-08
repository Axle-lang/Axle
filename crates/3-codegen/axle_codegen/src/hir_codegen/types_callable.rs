//! Callable shapes, projected onto Axle's types.
//!
//! Pipeline role: the two LLVM signatures a function *value* can carry,
//! and the aggregate the fat one lives in. Entry: HIR parameter and return
//! types. Exit: an inkwell `FunctionType` / `StructType`.
//!
//! Where the environment sits — and whether there is one at all — belongs
//! to [`axle_codegen_kernel::code_fn_type`], which knows nothing about
//! Axle. This module maps the types and delegates: a second site appending
//! the env itself would be a second definition of the convention, and the
//! two would agree until one of them was edited.

use super::types::HirTypeMapper;
use crate::error::CodegenError;
use axle_hir::HirType;
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::types::FunctionType;
use inkwell::types::StructType;

impl<'ctx> HirTypeMapper<'ctx> {
    /// The uniform fat-pointer representation of a first-class function
    /// value: `{ ptr code, ptr env }`. `code` is the code pointer (env is
    /// its trailing parameter); `env` points at the captured environment
    /// (null for a bare / non-capturing value). The two-pointer layout
    /// itself is the kernel's [`axle_codegen_kernel::fat_pointer_type`] —
    /// this is the `HirType::Function` projection onto it, so every
    /// function slot, the `FnValue` builder, and the indirect-call
    /// tear-down agree on the shape.
    pub(in crate::hir_codegen) fn closure_fat_type(&self) -> StructType<'ctx> {
        axle_codegen_kernel::fat_pointer_type(self.context)
    }

    /// The LLVM `FunctionType` of a function value's `code` pointer: the
    /// calling convention `ret (params…, ptr env)`. Every code pointer —
    /// a hoisted lambda's real body or a named function's adapter — takes
    /// the opaque environment as its **trailing** parameter (ignored when
    /// there is nothing to capture), so the indirect-call site and the
    /// closure-carrying definition agree on one fixed ABI. The env sits
    /// last precisely so the user parameters keep their natural LLVM
    /// slots `0..n` — the param-position attribute stamps need no offset.
    /// This is the sole builder of that ABI; callers never re-derive the
    /// env slot.
    pub(in crate::hir_codegen) fn closure_code_fn_type(
        &self,
        return_type: &HirType,
        params: &[&HirType],
    ) -> Result<FunctionType<'ctx>, CodegenError> {
        self.callable_fn_type(return_type, params, axle_codegen_kernel::CallShape::Fat)
    }

    /// The LLVM signature a callable of `shape` carries, with the HIR
    /// parameter types mapped through the ABI rules.
    ///
    /// Where the environment sits — and whether there is one at all — is
    /// [`axle_codegen_kernel::code_fn_type`]'s to say. This maps types and
    /// delegates: a second site appending the env itself would be a second
    /// definition of the convention, and the two would agree until one of
    /// them was edited.
    pub(in crate::hir_codegen) fn callable_fn_type(
        &self,
        return_type: &HirType,
        params: &[&HirType],
        shape: axle_codegen_kernel::CallShape,
    ) -> Result<FunctionType<'ctx>, CodegenError> {
        let mut param_tys: Vec<BasicMetadataTypeEnum<'ctx>> = Vec::with_capacity(params.len() + 1);
        for p in params {
            param_tys.push(self.param_abi_type(p)?.into());
        }
        let ret = match return_type {
            HirType::Unit => None,
            other => Some(self.map(other)?),
        };
        Ok(axle_codegen_kernel::code_fn_type(
            self.context,
            ret,
            &param_tys,
            shape,
        ))
    }
}
