//! The public `Compiler` builder — single entry point for running codegen.
//!
//! All paths consume HIR. Configuration is set via chainable `with_*`
//! methods; entry points take `&HirProgram` directly:
//!
//! - [`Compiler::compile_hir_to_ir_str`] — `HirProgram` → LLVM IR text
//! - [`Compiler::compile_hir_to_binary`] — `HirProgram` → native binary
//! - [`Compiler::compile_hir_to_bitcode`] — `HirProgram` → LLVM bitcode
//! - [`Compiler::link_with_stdlib`] — user HIR + stdlib bitcode → merged
//! - [`Compiler::merge_bitcodes`] — N bitcode blobs → 1
//!
//! Audit v5 Phase M retired the transitional `TypedProgram`-based
//! wrappers (`compile_to_ir`, `compile_to_binary`, `compile_hir_to_ir`).

use crate::binary::module_to_binary;
use crate::error::CodegenError;
use crate::target::TargetSpec;
use axle_hir::stdlib_metadata::StdlibMetadata;
use inkwell::context::Context;
use std::path::Path;

/// Convenience helper for the repeated error-wrapping idiom.
/// Audit §3.16.
fn codegen_err_vec(message: impl Into<String>) -> Vec<CodegenError> {
    vec![CodegenError::LlvmError { message: message.into() }]
}

/// Configuration for a single codegen run.
#[derive(Debug, Clone)]
pub struct Compiler {
    module_name: String,
    target: Option<TargetSpec>,
    /// Optional override for `StdlibMetadata`. `None` = use
    /// `StdlibMetadata::with_defaults()` (the historical behaviour
    /// of every `compile_hir_to_module` call). Audit §3.16 /
    /// BUG-CG-29: without this hook, every `Compiler`-routed build
    /// consumed the default metadata; forks that override
    /// `InternalRole::StringConcat` or ship custom stdlib modules
    /// had to skip `Compiler` entirely.
    stdlib_meta: Option<StdlibMetadata>,
}

impl Compiler {
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
            target: None,
            stdlib_meta: None,
        }
    }

    pub fn with_target(mut self, target: TargetSpec) -> Self {
        self.target = Some(target);
        self
    }

    /// Override the `StdlibMetadata` used by codegen. Falls back to
    /// `StdlibMetadata::with_defaults()` when unset. Audit §3.16.
    pub fn with_stdlib(mut self, meta: StdlibMetadata) -> Self {
        self.stdlib_meta = Some(meta);
        self
    }

    /// Build the module through the explicit-metadata codegen entry
    /// point so every `Compiler` path observes
    /// [`Self::with_stdlib`]. Internal helper — factored out so the
    /// four entry points below don't duplicate the branch.
    fn compile_module<'ctx>(
        &self,
        hir: &axle_hir::HirProgram,
        context: &'ctx Context,
    ) -> Result<inkwell::module::Module<'ctx>, Vec<CodegenError>> {
        let default_meta;
        let meta = match &self.stdlib_meta {
            Some(m) => m,
            None => {
                default_meta = StdlibMetadata::with_defaults();
                &default_meta
            }
        };
        crate::hir_codegen::compile_hir_to_module_with_meta(
            hir,
            context,
            &self.module_name,
            meta,
        )
    }

    /// Resolve the effective target spec — the one set via
    /// [`Self::with_target`], falling back to [`TargetSpec::host`].
    /// Audit E9 / BUG-CG-12/13: every codegen entry point routes
    /// through this instead of reading `cfg!(windows)` of the host
    /// directly, so cross-compile actually honours `with_target`.
    fn effective_target(&self) -> TargetSpec {
        self.target.clone().unwrap_or_else(TargetSpec::host)
    }

    /// Compile a [`HirProgram`] to LLVM IR text (preferred, audit Phase 13).
    pub fn compile_hir_to_ir_str(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<String, Vec<CodegenError>> {
        let context = Context::create();
        let module = self.compile_module(hir, &context)?;
        // Tag the IR with the requested triple so downstream tools
        // (and humans reading the IR) see the real target.
        module.set_triple(&inkwell::targets::TargetTriple::create(
            self.effective_target().triple(),
        ));
        Ok(module.print_to_string().to_string())
    }

    /// Compile a [`HirProgram`] directly to a native binary (preferred, audit Phase 13).
    pub fn compile_hir_to_binary(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        let context = Context::create();
        let module = self.compile_module(hir, &context)?;
        let target = self.effective_target();
        module_to_binary(&context, &module, &target, output)
            .map_err(|e| codegen_err_vec(format!("Failed to emit binary: {}", e)))
    }

    /// Compile an [`axle_hir::HirProgram`] straight to LLVM bitcode.
    ///
    /// Audit `AXLE_STDLIB_REFONTE.md` §5.6 — entry point for the stdlib
    /// build pipeline.
    pub fn compile_hir_to_bitcode(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::create();
        let module = self.compile_module(hir, &context)?;
        Ok(module.write_bitcode_to_memory().as_slice().to_vec())
    }

    /// Compile HIR to bitcode and write to `output`.
    pub fn compile_hir_to_bitcode_file(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        let bytes = self.compile_hir_to_bitcode(hir)?;
        if let Some(parent) = output.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    codegen_err_vec(format!("failed to create {}: {}", parent.display(), e))
                })?;
            }
        }
        std::fs::write(output, &bytes).map_err(|e| {
            codegen_err_vec(format!("failed to write {}: {}", output.display(), e))
        })
    }

    /// Compile user HIR and link against the supplied stdlib bitcode.
    ///
    /// Audit `AXLE_STDLIB_REFONTE.md` §11.
    pub fn link_with_stdlib(
        &self,
        user_hir: &axle_hir::HirProgram,
        stdlib_bitcode: &[u8],
    ) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::create();
        let user_module = self.compile_module(user_hir, &context)?;

        let stdlib_mem = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range(
            stdlib_bitcode,
            "stdlib.bc",
        );
        let stdlib_module =
            inkwell::module::Module::parse_bitcode_from_buffer(&stdlib_mem, &context).map_err(
                |e| codegen_err_vec(format!("failed to parse stdlib bitcode: {}", e)),
            )?;

        user_module
            .link_in_module(stdlib_module)
            .map_err(|e| codegen_err_vec(format!("llvm-link failed: {}", e)))?;

        Ok(user_module.write_bitcode_to_memory().as_slice().to_vec())
    }

    /// Merge N precompiled bitcode blobs into one.
    ///
    /// Audit `AXLE_STDLIB_REFONTE.md` §5.6.
    pub fn merge_bitcodes(&self, bitcodes: &[&[u8]]) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::create();
        let accumulator = context.create_module(&self.module_name);

        for (idx, bc) in bitcodes.iter().enumerate() {
            let name = format!("merge-input-{}", idx);
            let buf = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range(bc, &name);
            let module = inkwell::module::Module::parse_bitcode_from_buffer(&buf, &context)
                .map_err(|e| codegen_err_vec(format!("failed to parse {}: {}", name, e)))?;
            accumulator.link_in_module(module).map_err(|e| {
                codegen_err_vec(format!("llvm-link of {} failed: {}", name, e))
            })?;
        }
        Ok(accumulator.write_bitcode_to_memory().as_slice().to_vec())
    }
}
