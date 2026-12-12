//! The entry that lowers a whole HIR program into one LLVM module.
//!
//! Entry: a [`ProgramLowering`] naming the sema-complete `HirProgram`, the
//! stdlib metadata its ABI roles resolve through and the options of the run,
//! lowered into a caller-owned `Context`. Exit: a module populated with a
//! frozen function table, or every refusal the lowering raised.

use axle_hir::program::HirProgram;
use axle_hir_exports::StdlibMetadata;

use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::module::Module;

use crate::error::CodegenError;
use crate::options::CodegenOptions;
use crate::ProgramCodegen;

/// One lowering run: what to lower and how.
///
/// The caller owns the [`Context`] passed to [`Self::lower`], so several
/// modules (one per codegen unit) can share one.
pub struct ProgramLowering<'a> {
    /// The program, with every sema pass already run.
    pub hir: &'a HirProgram,
    /// The name of the module that comes out.
    pub module_name: &'a str,
    /// The stdlib metadata through which `crate::abi_resolver::AbiResolver`
    /// routes the internal roles (`internal_functions`).
    pub metadata: &'a StdlibMetadata,
    /// The tunables of the run.
    pub options: CodegenOptions,
}

impl ProgramLowering<'_> {
    /// Lower the program into a fresh module of `context`.
    pub fn lower<'ctx>(self, context: &'ctx Context) -> Result<Module<'ctx>, Vec<CodegenError>> {
        let Self {
            hir,
            module_name,
            metadata,
            options,
        } = self;
        let mut cg =
            ProgramCodegen::new_with_opts(context, module_name, metadata.clone(), hir, options)
                .map_err(|error| vec![error])?;
        cg.compile()?;
        Ok(cg.into_module())
    }
}

/// Lower `hir` with the default stdlib metadata and options; the form a test
/// writes when the run itself is not what it pins.
#[cfg(test)]
pub(crate) fn compile_hir_to_module<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta_and_opts(
        hir,
        context,
        module_name,
        &StdlibMetadata::with_defaults(),
        CodegenOptions::default(),
    )
}

/// Lower `hir` with explicit metadata and options.
#[cfg(test)]
pub(crate) fn compile_hir_to_module_with_meta_and_opts<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
    metadata: &StdlibMetadata,
    options: CodegenOptions,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    ProgramLowering {
        hir,
        module_name,
        metadata,
        options,
    }
    .lower(context)
}

#[cfg(test)]
mod tests {
    use axle_hir::program::HirProgram;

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
