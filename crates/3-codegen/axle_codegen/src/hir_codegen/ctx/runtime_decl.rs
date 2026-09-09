//! Declaring a runtime extern on the module.
//!
//! The C-ABI symbols codegen calls — `malloc`, the arena's cursor helpers, the
//! exception primitives — are addressed by *name*, never by a `FunctionId`, so
//! they do not pass through `ModuleCg::declare_function` and do not perturb the
//! index that pass 3 relies on.
//!
//! Naming is how they deduplicate, and it is also how they can go wrong: two
//! sites asking for one symbol under two shapes both get the first site's
//! `FunctionValue`, and the second builds its call against a signature the
//! callee does not have. The linker resolves it either way and nothing faults
//! at the boundary.
//!
//! Two guards answer that, and they answer different halves. The first
//! compares a declaration to whatever the *first* site asked for. The second
//! compares it to `abi::runtime_fn`, the row the runtime's own `extern "C"` is
//! written against — because every site can agree with every other and all of
//! them differ from the runtime. A symbol with no row declares freely: the
//! table is partial by design, and gating on its own incompleteness would
//! refuse what it never claimed.

use axle_codegen_kernel::abi_fn_type;
use axle_common::abi::runtime_fn::def_for_symbol;
use inkwell::types::FunctionType;
use inkwell::values::FunctionValue;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::attrs::runtime_attrs;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Idempotently declare a runtime function on the current module.
    /// Returns the existing `FunctionValue` if one is already bound
    /// to `symbol`, otherwise adds it with the provided type.
    ///
    /// **Bypasses [`ModuleCg::declare_function`] by design**: dedup is by
    /// symbol name, so nothing here touches the `mcg.functions` index that
    /// [`ModuleCg::functions`]'s freeze protects.
    ///
    /// # Errors
    /// `msg::runtime_signature_conflict` when `symbol` is already bound with a
    /// different function type, and `msg::runtime_signature_off_catalogue`
    /// when `fn_ty` is not the shape `abi::runtime_fn` declares. The two
    /// halves are the module `//!`'s subject; the signature is the SSOT for a
    /// runtime symbol's shape, mirroring CONV-005 for its name.
    pub(in crate::hir_codegen) fn declare_runtime_fn(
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
        if let Some(def) = def_for_symbol(symbol) {
            let catalogued = abi_fn_type(self.context, def.params, def.ret);
            if catalogued != fn_ty {
                return Err(internal_err(msg::runtime_signature_off_catalogue(
                    symbol, catalogued, fn_ty,
                )));
            }
        }
        let fn_val = self.mcg.module.add_function(symbol, fn_ty, None);
        // Attributes are attached at first declaration only — the
        // short-circuit above returns the already-attributed function on every
        // later lookup, so the catalogue is consulted once per symbol per
        // module. A symbol absent from it declares nothing, which LLVM reads as
        // "may unwind and may read and write every location".
        runtime_attrs::apply(self.context, symbol, fn_val)?;
        Ok(fn_val)
    }
}
