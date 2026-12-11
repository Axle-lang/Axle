//! Declaring a runtime extern on the module.
//!
//! The C-ABI symbols codegen calls — `malloc`, the arena's slow path, the
//! exception primitives — are addressed by *name*, never a `FunctionId`, so they
//! stay out of `ModuleCg::declare_function` and the index pass 3 relies on.
//!
//! A call site that states the callee's signature can state one the callee
//! does not have: the linker resolves the symbol either way and the callee
//! reads a frame the caller never built. So a site does not state it.
//! [`ProgramCodegen::declare_runtime`] reads the shape from `abi::runtime_fn`,
//! the table the runtime's own `extern "C"` is written against.
//! [`ProgramCodegen::declare_shaped_fn`] serves the symbols no row can hold (an
//! LLVM intrinsic, a per-shape SIMD kernel, a stdlib name mangled at the site),
//! where the caller builds the type because nobody else can.
//!
//! Each door refuses the other's symbols, so the table decides and the families
//! cannot mix: a catalogued symbol declared by hand is a shape stated twice and
//! checked never.

use axle_common::abi::runtime_fn::{def_for_symbol, ParamTy, ReturnTy};

use axle_codegen_llvm_kernel::calls;
use axle_codegen_llvm_kernel::ir::Function;
use axle_codegen_llvm_kernel::types::FnRepr;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::attrs::runtime_attrs;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Declare the catalogued runtime symbol `symbol`, or hand back the
    /// declaration already on the module.
    ///
    /// # Errors
    /// `msg::runtime_symbol_uncatalogued` when no row declares `symbol`; a site
    /// that knows the signature goes through [`Self::declare_shaped_fn`].
    pub(in crate::hir_codegen) fn declare_runtime(
        &mut self,
        symbol: &str,
    ) -> Result<Function<'ctx>, CodegenError> {
        let def = def_for_symbol(symbol)
            .ok_or_else(|| internal_err(msg::runtime_symbol_uncatalogued(symbol)))?;
        let params: Vec<calls::AbiParam> = def.params.iter().copied().map(abi_param).collect();
        let fn_ty = calls::abi_fn_type(self.types(), &params, abi_return(def.ret));
        self.declare_named(symbol, fn_ty)
    }

    /// Declare `symbol` with a signature the caller derived, for the symbols no
    /// table can hold. Dedup is by name, so nothing here touches the
    /// `mcg.functions` index its freeze protects.
    ///
    /// # Errors
    /// `msg::runtime_symbol_is_catalogued` when `symbol` has a row: the table
    /// owns that signature. `msg::runtime_signature_conflict` when `symbol` is
    /// already declared with a different type, which would hand a second site
    /// the first site's `Function` to call through the wrong frame.
    pub(in crate::hir_codegen) fn declare_shaped_fn(
        &mut self,
        symbol: &str,
        fn_ty: FnRepr<'ctx>,
    ) -> Result<Function<'ctx>, CodegenError> {
        if def_for_symbol(symbol).is_some() {
            return Err(internal_err(msg::runtime_symbol_is_catalogued(symbol)));
        }
        self.declare_named(symbol, fn_ty)
    }

    /// The half both doors share: add `symbol`, or hand back the declaration
    /// already there.
    fn declare_named(
        &mut self,
        symbol: &str,
        fn_ty: FnRepr<'ctx>,
    ) -> Result<Function<'ctx>, CodegenError> {
        if let Some(f) = self.mcg.module.function(symbol) {
            let existing = f.repr();
            if existing != fn_ty {
                return Err(internal_err(msg::runtime_signature_conflict(
                    symbol, existing, fn_ty,
                )));
            }
            return Ok(f);
        }
        let fn_val = self.mcg.module.declare_function(symbol, fn_ty, None);
        // First declaration only: the lookup above returns the attributed
        // function afterwards. A symbol the catalogue does not name gets none.
        runtime_attrs::apply(self.types(), symbol, fn_val)?;
        Ok(fn_val)
    }
}

/// The catalogue's parameter vocabulary, mapped onto the kernel's. Two enums
/// on purpose: the kernel names no Axle table, so they meet at this `match`,
/// where a shape added on either side breaks.
fn abi_param(p: ParamTy) -> calls::AbiParam {
    match p {
        ParamTy::Ptr => calls::AbiParam::Ptr,
        ParamTy::I32 => calls::AbiParam::I32,
        ParamTy::I64 => calls::AbiParam::I64,
        ParamTy::F64 => calls::AbiParam::F64,
    }
}

/// [`abi_param`]'s companion for the return position.
fn abi_return(r: ReturnTy) -> calls::AbiReturn {
    match r {
        ReturnTy::Void => calls::AbiReturn::Void,
        ReturnTy::Ptr => calls::AbiReturn::Ptr,
        ReturnTy::I32 => calls::AbiReturn::I32,
        ReturnTy::I64 => calls::AbiReturn::I64,
        ReturnTy::Bool => calls::AbiReturn::Bool,
    }
}
