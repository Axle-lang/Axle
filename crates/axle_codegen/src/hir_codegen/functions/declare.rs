//! Pass 1: register the LLVM function for each `HirFunction`.
//! Signature only — bodies are emitted in pass 2 via
//! [`super::emit_body`].

use super::super::{inline_hint, param_attrs, ProgramCodegen};
use super::return_policy::effective_return_type;
use crate::error::CodegenError;
use axle_hir::{HirFunction, HirType};

/// Register the LLVM function for a `HirFunction`. Stores the
/// resulting `FunctionValue` in `ProgramCodegen.functions`, indexed by
/// the same position `HirProgram.functions` uses.
pub(in crate::hir_codegen) fn declare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    let effective_return = effective_return_type(f);
    let param_types: Vec<HirType> = f.params.iter().map(|p| p.ty.clone()).collect();
    let fn_ty = cg
        .mcg
        .type_mapper
        .function_type(&effective_return, &param_types)?;
    let llvm_fn = cg.mcg.module.add_function(&f.name, fn_ty, None);
    inline_hint::apply_if_trivial(cg.context, llvm_fn, f);
    param_attrs::apply(cg.context, llvm_fn, &f.params);
    cg.mcg.declare_function(llvm_fn);
    Ok(())
}
