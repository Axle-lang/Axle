//! The public `Compiler` builder — single entry point for running codegen.
//!
//! All paths consume HIR. The legacy AST-based `Codegen` struct has been
//! retired (C.HIR.13b). Configuration is set via chainable `with_*` methods;
//! the final step is one of:
//!
//! - [`Compiler::compile_to_ir`] — `TypedProgram` → LLVM IR text
//! - [`Compiler::compile_to_binary`] — `TypedProgram` → native binary
//! - [`Compiler::compile_hir_to_bitcode`] — `HirProgram` → LLVM bitcode
//! - [`Compiler::link_with_stdlib`] — user HIR + stdlib bitcode → merged bitcode
//! - [`Compiler::merge_bitcodes`] — N bitcode blobs → 1

use crate::binary::module_to_binary;
use crate::error::CodegenError;
use crate::target::TargetSpec;
use axle_hir::TypedProgram;
use inkwell::context::Context;
use std::path::Path;

/// Configuration for a single codegen run.
#[derive(Debug, Clone)]
pub struct Compiler {
    module_name: String,
    target: Option<TargetSpec>,
}

impl Compiler {
    pub fn new(module_name: impl Into<String>) -> Self {
        Self { module_name: module_name.into(), target: None }
    }

    pub fn with_target(mut self, target: TargetSpec) -> Self {
        self.target = Some(target);
        self
    }

    /// Compile a [`TypedProgram`] to LLVM IR text via the HIR codegen.
    ///
    /// Returns an error if `typed.hir` is `None` — callers must have
    /// run `axle_sema::analyze` successfully before reaching here.
    pub fn compile_to_ir(&self, typed: &TypedProgram) -> Result<String, Vec<CodegenError>> {
        self.compile_hir_to_ir(typed)
    }

    /// Compile the HIR in a [`TypedProgram`] to LLVM IR text.
    pub fn compile_hir_to_ir(&self, typed: &TypedProgram) -> Result<String, Vec<CodegenError>> {
        let hir = typed.hir.as_ref().ok_or_else(|| {
            vec![CodegenError::Internal {
                message: "compile_hir_to_ir called on TypedProgram without hir — \
                          did sema::analyze succeed?"
                    .into(),
            }]
        })?;
        let context = Context::create();
        let module =
            crate::hir_codegen::compile_hir_to_module(hir, &context, &self.module_name)?;
        Ok(module.print_to_string().to_string())
    }

    /// Compile a [`TypedProgram`] directly to a native binary.
    pub fn compile_to_binary(
        &self,
        typed: &TypedProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        let hir = typed.hir.as_ref().ok_or_else(|| {
            vec![CodegenError::Internal {
                message: "compile_to_binary called on TypedProgram without hir — \
                          did sema::analyze succeed?"
                    .into(),
            }]
        })?;
        let context = Context::create();
        let module =
            crate::hir_codegen::compile_hir_to_module(hir, &context, &self.module_name)?;
        module_to_binary(&context, &module, output).map_err(|e| {
            vec![CodegenError::LlvmError {
                message: format!("Failed to emit binary: {}", e),
            }]
        })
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
        let module =
            crate::hir_codegen::compile_hir_to_module(hir, &context, &self.module_name)?;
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
                    vec![CodegenError::LlvmError {
                        message: format!("failed to create {}: {}", parent.display(), e),
                    }]
                })?;
            }
        }
        std::fs::write(output, &bytes).map_err(|e| {
            vec![CodegenError::LlvmError {
                message: format!("failed to write {}: {}", output.display(), e),
            }]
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
        let user_module =
            crate::hir_codegen::compile_hir_to_module(user_hir, &context, &self.module_name)?;

        let stdlib_mem = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range(
            stdlib_bitcode,
            "stdlib.bc",
        );
        let stdlib_module =
            inkwell::module::Module::parse_bitcode_from_buffer(&stdlib_mem, &context).map_err(
                |e| {
                    vec![CodegenError::LlvmError {
                        message: format!("failed to parse stdlib bitcode: {}", e),
                    }]
                },
            )?;

        user_module.link_in_module(stdlib_module).map_err(|e| {
            vec![CodegenError::LlvmError {
                message: format!("llvm-link failed: {}", e),
            }]
        })?;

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
                .map_err(|e| {
                    vec![CodegenError::LlvmError {
                        message: format!("failed to parse {}: {}", name, e),
                    }]
                })?;
            accumulator.link_in_module(module).map_err(|e| {
                vec![CodegenError::LlvmError {
                    message: format!("llvm-link of {} failed: {}", name, e),
                }]
            })?;
        }
        Ok(accumulator.write_bitcode_to_memory().as_slice().to_vec())
    }
}
