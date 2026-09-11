//! Declaring a runtime extern on the module.
//!
//! The C-ABI symbols codegen calls — `malloc`, the arena's slow path, the
//! exception primitives — are addressed by *name*, never by a `FunctionId`, so
//! they do not pass through `ModuleCg::declare_function` and do not perturb the
//! index that pass 3 relies on.
//!
//! Naming is also how they go wrong. A call site that states the callee's
//! signature can state one the callee does not have: the linker resolves the
//! symbol either way, nothing faults at the boundary, and the callee reads a
//! frame the caller never built.
//!
//! So a site does not state it. [`ProgramCodegen::declare_runtime`] takes a
//! symbol and reads the shape from `abi::runtime_fn`, which is what the
//! runtime's own `extern "C"` is written against.
//! [`ProgramCodegen::declare_shaped_fn`] is the other door, for the symbols
//! that have no row and cannot have one — an LLVM intrinsic whose signature is
//! derived from the shape it is instantiated at, a per-shape SIMD kernel, a
//! stdlib name mangled at the site. There the caller builds the type because
//! nobody else can.
//!
//! Which door a symbol belongs at is not the caller's to judge: each refuses
//! the other's symbols, so the table decides and the two families cannot mix.
//! Without that, a catalogued symbol declared by hand is a shape stated twice
//! and checked never, which is the whole failure this file exists to close.

use inkwell::types::FunctionType;
use inkwell::values::FunctionValue;

use axle_codegen_kernel::calls;
use axle_common::abi::runtime_fn::{def_for_symbol, ParamTy, ReturnTy};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::attrs::runtime_attrs;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Declare the catalogued runtime symbol `symbol`, or hand back the
    /// declaration already on the module.
    ///
    /// # Errors
    /// `msg::runtime_symbol_uncatalogued` when no row declares `symbol` — the
    /// signature has to come from somewhere, and a site that knows it should be
    /// saying so through [`Self::declare_shaped_fn`].
    pub(in crate::hir_codegen) fn declare_runtime(
        &mut self,
        symbol: &str,
    ) -> Result<FunctionValue<'ctx>, CodegenError> {
        let def = def_for_symbol(symbol)
            .ok_or_else(|| internal_err(msg::runtime_symbol_uncatalogued(symbol)))?;
        let params: Vec<calls::AbiParam> = def.params.iter().copied().map(abi_param).collect();
        let fn_ty = calls::abi_fn_type(self.context, &params, abi_return(def.ret));
        self.declare_named(symbol, fn_ty)
    }

    /// Declare `symbol` with a signature the caller derived.
    ///
    /// For the symbols no table can hold: an LLVM intrinsic, whose shape is its
    /// instantiation; a SIMD kernel, one per lane count; a stdlib name mangled
    /// from a module path. Everything else goes through [`Self::declare_runtime`].
    ///
    /// **Bypasses `ModuleCg::declare_function` by design**: dedup is by symbol
    /// name, so nothing here touches the `mcg.functions` index that its freeze
    /// protects.
    ///
    /// # Errors
    /// `msg::runtime_symbol_is_catalogued` when `symbol` has a row: the table
    /// owns that signature and [`Self::declare_runtime`] is how it is read.
    /// `msg::runtime_signature_conflict` when `symbol` is already declared with
    /// a different type — dedup is by name, so without this a second site would
    /// silently receive the first site's `FunctionValue` and call it through
    /// the wrong frame.
    pub(in crate::hir_codegen) fn declare_shaped_fn(
        &mut self,
        symbol: &str,
        fn_ty: FunctionType<'ctx>,
    ) -> Result<FunctionValue<'ctx>, CodegenError> {
        if def_for_symbol(symbol).is_some() {
            return Err(internal_err(msg::runtime_symbol_is_catalogued(symbol)));
        }
        self.declare_named(symbol, fn_ty)
    }

    /// Add `symbol` to the module, or hand back the declaration already there.
    ///
    /// The half both doors share, once the signature's provenance is settled.
    fn declare_named(
        &mut self,
        symbol: &str,
        fn_ty: FunctionType<'ctx>,
    ) -> Result<FunctionValue<'ctx>, CodegenError> {
        if let Some(f) = self.mcg.module.get_function(symbol) {
            let existing = f.get_type();
            if existing != fn_ty {
                return Err(internal_err(msg::runtime_signature_conflict(
                    symbol, existing, fn_ty,
                )));
            }
            return Ok(f);
        }
        let fn_val = self.mcg.module.add_function(symbol, fn_ty, None);
        // Attributes are attached at first declaration only — the short-circuit
        // above returns the already-attributed function on every later lookup.
        // A symbol the attribute catalogue does not name declares nothing,
        // which LLVM reads as "may unwind and may read and write every
        // location".
        runtime_attrs::apply(self.context, symbol, fn_val)?;
        Ok(fn_val)
    }
}

/// The catalogue's parameter vocabulary, mapped onto the kernel's.
///
/// Two enums for one set of shapes, on purpose: the row belongs to Axle's
/// runtime table and the kernel names no Axle table, so the two meet at this
/// `match` rather than by one crate reading the other's type. A shape added on
/// either side breaks here, which is where it should.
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
