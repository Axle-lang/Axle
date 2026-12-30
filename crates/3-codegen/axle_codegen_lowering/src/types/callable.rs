//! Callable shapes, projected onto Axle's types.
//!
//! Pipeline role: the two LLVM signatures a function *value* can carry,
//! and the aggregate the fat one lives in. Entry: HIR parameter and return
//! types. Exit: an [`FnRepr`] / a [`StructRepr`].
//!
//! Where the environment sits — and whether there is one at all — belongs
//! to [`axle_codegen_llvm_kernel::calls::code_fn_type`], which knows nothing about
//! Axle. This module maps the types and delegates: a second site appending
//! the env itself would be a second definition of the convention, and the
//! two would agree until one of them was edited.

use axle_common::IntBits;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ParamPassing;

use axle_hir::program::HirParameter;

use axle_codegen_llvm_kernel::calls::{CallShape, FnParams};
use axle_codegen_llvm_kernel::types::{FnRepr, Packing, Repr, StructRepr};
use axle_codegen_llvm_kernel::{calls, types};

use super::table::HirTypeMapper;
use crate::error::CodegenError;
use crate::read;

/// Parameters a signature may carry beyond the user's: the closure environment
/// and the failure record.
const IMPLICIT_PARAMS: usize = 2;

/// One parameter of a signature: its type and how it crosses the boundary.
///
/// What the LLVM slot is depends on both — a `mut` struct is a pointer to the
/// caller's storage, the same struct under any other prefix is the aggregate —
/// so a signature is built from this pair and never from the type alone.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AbiParam<'a> {
    pub ty: &'a HirType,
    pub passing: ParamPassing,
}

impl<'a> AbiParam<'a> {
    /// The parameter as the declaration sema stamped it.
    pub(crate) fn declared(p: &'a HirParameter) -> Self {
        Self {
            ty: read::parameter::ty(p),
            passing: read::parameter::passing(p),
        }
    }

    /// Whether the slot of the signature holds the address of the value's storage
    /// rather than the value.
    ///
    /// A static `T[N]` does under every convention: by value it forces a full
    /// `[N x T]` load per call site and a matching store in the callee, which
    /// instruction selection expands element by element, so a large array would never
    /// finish compiling.
    pub(crate) fn crosses_as_address(self) -> bool {
        self.passing.is_through_pointer() || self.ty.is_static_array()
    }

    /// A parameter of a function value's signature, which carries no passing:
    /// a function with a by-address parameter is not a function value.
    pub(crate) fn of_function_value(ty: &'a HirType) -> Self {
        Self {
            ty,
            passing: ParamPassing::ByValue,
        }
    }
}

/// How a callable carries a failure, if at all.
///
/// [`Self::Tagged`] is what a function this program compiles takes when
/// something can leave it: a trailing `ptr` — the failure record its caller owns
/// and the callee writes the payload into — and a return of `{ i64 tag, T }`,
/// `tag == 0` meaning `T` is the result. Last for the reason the closure
/// environment is last: the user parameters keep their LLVM slots, so every
/// param-position stamp needs no offset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum FailShape {
    #[default]
    None,
    Tagged,
}

impl<'ctx> HirTypeMapper<'ctx> {
    /// The uniform fat-pointer representation of a first-class function
    /// value: `{ ptr code, ptr env }`. `code` is the code pointer (env is
    /// its trailing parameter); `env` points at the captured environment
    /// (null for a bare / non-capturing value). The two-pointer layout
    /// itself is the kernel's [`axle_codegen_llvm_kernel::types::fat_pointer_type`] —
    /// this is the `HirType::Function` projection onto it, so every
    /// function slot, the `FnValue` builder, and the indirect-call
    /// tear-down agree on the shape.
    pub(crate) fn closure_fat_type(&self) -> StructRepr<'ctx> {
        types::fat_pointer_type(self.types)
    }

    /// The signature of a function value's `code` pointer: the
    /// calling convention `ret (params…, ptr env)`. Every code pointer —
    /// a hoisted lambda's real body or a named function's adapter — takes
    /// the opaque environment as its **trailing** parameter (ignored when
    /// there is nothing to capture), so the indirect-call site and the
    /// closure-carrying definition agree on one fixed ABI. The env sits
    /// last precisely so the user parameters keep their natural LLVM
    /// slots `0..n` — the param-position attribute stamps need no offset.
    pub(crate) fn closure_code_fn_type(
        &self,
        return_type: &HirType,
        params: &[AbiParam<'_>],
    ) -> Result<FnRepr<'ctx>, CodegenError> {
        self.callable_fn_type(return_type, params, CallShape::Fat, FailShape::None)
    }

    /// The LLVM signature a callable of `shape` carries, with the HIR
    /// parameter types mapped through the ABI rules.
    pub(crate) fn callable_fn_type(
        &self,
        return_type: &HirType,
        params: &[AbiParam<'_>],
        shape: CallShape,
        fail: FailShape,
    ) -> Result<FnRepr<'ctx>, CodegenError> {
        let mut param_tys = FnParams::with_capacity(params.len() + IMPLICIT_PARAMS);
        for p in params {
            param_tys.push(self.param_abi_type(*p)?);
        }
        if fail == FailShape::Tagged {
            param_tys.push(self.types.pointer());
        }
        let ret = match return_type {
            HirType::Unit => None,
            other => Some(self.map(other)?),
        };
        Ok(calls::code_fn_type(
            self.types,
            self.carry_failure(ret, fail),
            &param_tys,
            shape,
        ))
    }

    /// The LLVM return type a callable of `fail` carries.
    ///
    /// The tag leads, so a `void ! E` callee returns a bare `i64` and every
    /// other return is the pair the caller branches on.
    pub(crate) fn carry_failure(
        &self,
        ret: Option<Repr<'ctx>>,
        fail: FailShape,
    ) -> Option<Repr<'ctx>> {
        match (fail, ret) {
            (FailShape::None, ret) => ret,
            // Nothing to carry but the tag, so the pair collapses to it.
            (FailShape::Tagged, None) => Some(self.types.int(IntBits::B64).into()),
            (FailShape::Tagged, Some(value)) => {
                let fields = vec![self.types.int(IntBits::B64).into(), value];
                Some(self.types.struct_of(&fields, Packing::Padded).into())
            }
        }
    }
}

#[cfg(test)]
#[path = "callable_tests.rs"]
mod tests;
