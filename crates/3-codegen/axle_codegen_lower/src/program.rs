//! The entry points that lower a whole HIR program into one LLVM module.
//!
//! Entry: a sema-complete `HirProgram` and a caller-owned `Context`. Exit: a
//! module populated with a frozen function table, or every refusal the
//! lowering raised.

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;

use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::module::Module;

use crate::error::CodegenError;
use crate::options::CodegenOptions;
use crate::ProgramCodegen;

/// Compile an HIR program into a fresh LLVM module (empty stdlib metadata).
///
/// The caller owns the [`Context`] so multiple modules can share one.
pub fn compile_hir_to_module<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta(hir, context, module_name, &StdlibMetadata::with_defaults())
}

/// [`compile_hir_to_module`] with explicit stdlib metadata, through which the
/// `crate::abi_resolver::AbiResolver` routes internal roles
/// (`internal_functions`).
pub fn compile_hir_to_module_with_meta<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
    meta: &StdlibMetadata,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta_and_opts(
        hir,
        context,
        module_name,
        meta,
        CodegenOptions::default(),
    )
}

/// The most general entry point: also takes [`CodegenOptions`].
pub fn compile_hir_to_module_with_meta_and_opts<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
    meta: &StdlibMetadata,
    opts: CodegenOptions,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    let mut cg = ProgramCodegen::new_with_opts(context, module_name, meta.clone(), hir, opts)
        .map_err(|e| vec![e])?;
    cg.compile(hir)?;
    Ok(cg.into_module())
}

#[cfg(test)]
mod tests {
    use axle_hir::HirProgram;

    use super::*;

    #[test]
    fn compile_empty_program_produces_empty_module() {
        let context = Context::new();
        let hir = HirProgram::new();
        let module = compile_hir_to_module(&hir, &context, "empty").expect("must compile");
        module
            .verify()
            .expect("empty module must verify as valid LLVM IR");
        assert!(module.first_function().is_none());
    }
}
