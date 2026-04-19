//! The public `Compiler` builder — single entry point for running
//! codegen.
//!
//! Replaces the four `compile_*` free functions that used to live in
//! `lib.rs` (audit §4.6). Configuration is set via chainable
//! `with_*` methods; the final step is one of:
//!
//! - [`Compiler::compile_ast_to_ir`] — pure AST → LLVM IR text
//! - [`Compiler::compile_to_ir`] — `TypedProgram` → LLVM IR text
//!   (preferred; consumes sema's CallGraph / FieldResolution /
//!   OwnershipMap directly)
//! - [`Compiler::compile_ast_to_binary`] — pure AST → native binary
//! - [`Compiler::compile_to_binary`] — `TypedProgram` → native binary
//!
//! Example:
//! ```no_run
//! use axle_codegen::Compiler;
//! # let typed = unimplemented!();
//! let ir = Compiler::new("main").compile_to_ir(&typed).unwrap();
//! ```

use crate::binary::module_to_binary;
use crate::codegen::Codegen;
use crate::error::CodegenError;
use crate::target::TargetSpec;
use axle_ast::Program;
use axle_hir::TypedProgram;
use inkwell::context::Context;
use std::path::Path;

/// Configuration for a single codegen run.
///
/// Construct with [`Compiler::new`], tweak with `with_*` methods,
/// then hand an AST or TypedProgram to one of the `compile_*`
/// methods. A new LLVM `Context` is created internally per
/// compilation — no shared state between runs.
#[derive(Debug, Clone)]
pub struct Compiler {
    module_name: String,
    target: Option<TargetSpec>,
}

impl Compiler {
    /// Create a new Compiler with default configuration (native target,
    /// verification enabled).
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
            target: None,
        }
    }

    /// Override the target platform (cross-compilation).
    pub fn with_target(mut self, target: TargetSpec) -> Self {
        self.target = Some(target);
        self
    }

    /// Compile a sema-annotated `Program` (no aux maps) to LLVM IR text.
    ///
    /// This is the legacy path — prefer [`compile_to_ir`] when you have
    /// a [`TypedProgram`]. See `axle_sema::analyze` for how to produce
    /// one.
    pub fn compile_ast_to_ir(
        &self,
        program: &Program,
    ) -> Result<String, Vec<CodegenError>> {
        let context = Context::create();
        let mut codegen = self.codegen(&context);
        codegen.compile_to_ir(program)
    }

    /// Compile a [`TypedProgram`] (AST + NodeId-keyed aux maps) to
    /// LLVM IR text.
    ///
    /// Preferred entry point.
    ///
    /// Since C.HIR.12 (audit §7 Phase 5) this routes through the
    /// HIR codegen when `typed.hir.is_some()` — the sema pipeline
    /// attaches the HIR on every successful analyze, so this is
    /// the common path. The legacy AST codegen is kept as a
    /// fallback for the rare `TypedProgram` produced with no HIR
    /// (unit-test artifacts, diagnostic flows). Setting the
    /// `AXLE_CODEGEN=ast` env var also forces the legacy path,
    /// used for bisecting regressions during the bascule.
    pub fn compile_to_ir(&self, typed: &TypedProgram) -> Result<String, Vec<CodegenError>> {
        let force_ast = std::env::var("AXLE_CODEGEN")
            .map(|v| v == "ast")
            .unwrap_or(false);
        if !force_ast && typed.hir.is_some() {
            return self.compile_hir_to_ir(typed);
        }
        let context = Context::create();
        let mut codegen = self.codegen(&context);
        codegen.load_typed_program(typed);
        codegen.compile_to_ir(&typed.program)
    }

    /// Compile the HIR carried by a [`TypedProgram`] directly into
    /// LLVM IR text via the experimental HIR codegen path.
    ///
    /// Returns an error if `typed.hir` is `None` — callers must have
    /// run `axle_sema::analyze` successfully (which attaches the HIR)
    /// before reaching this entry point. Intended for A/B comparison
    /// with [`compile_to_ir`] while the bascule is in progress; the
    /// AST-consuming path stays the production default until the HIR
    /// codegen reaches feature parity.
    pub fn compile_hir_to_ir(
        &self,
        typed: &TypedProgram,
    ) -> Result<String, Vec<CodegenError>> {
        let hir = typed.hir.as_ref().ok_or_else(|| {
            vec![CodegenError::Internal {
                message:
                    "compile_hir_to_ir called on a TypedProgram without hir — \
                     did sema::analyze succeed?"
                        .into(),
            }]
        })?;
        let context = Context::create();
        let module = crate::hir_codegen::compile_hir_to_module(hir, &context, &self.module_name)?;
        Ok(module.print_to_string().to_string())
    }

    /// Compile an [`axle_hir::HirProgram`] straight to LLVM bitcode.
    ///
    /// Audit `AXLE_STDLIB_REFONTE.md` §5.6. Central entry point for
    /// the stdlib build pipeline: `axle_stdlib/build.rs` compiles
    /// every non-native Axle function (factories, glue) through this
    /// method and writes the resulting `.bc` to
    /// `target/.../stdlib.bc`, which the user-program pipeline
    /// `llvm-link`s against at S.11 time.
    ///
    /// Takes a raw `HirProgram` (not a `TypedProgram`) because the
    /// stdlib build runs sema internally and produces a standalone
    /// HIR — there's no user AST involved.
    pub fn compile_hir_to_bitcode(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::create();
        let module =
            crate::hir_codegen::compile_hir_to_module(hir, &context, &self.module_name)?;
        let buf = module.write_bitcode_to_memory();
        Ok(buf.as_slice().to_vec())
    }

    /// Convenience: run [`compile_hir_to_bitcode`] and write the
    /// resulting bytes to `output`. Creates parent directories as
    /// needed.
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

    /// Compile a user `HirProgram` and `llvm-link` its output with
    /// the supplied stdlib bitcode, returning the merged bitcode.
    ///
    /// Audit `AXLE_STDLIB_REFONTE.md` §11. The end-to-end link
    /// sequence becomes:
    ///
    ///   1. `stdlib_bc = include_bytes!("…/stdlib.bc")` at
    ///      `axle.exe` build time (post-S.8 embedding).
    ///   2. User compilation: `link_with_stdlib(user_hir, stdlib_bc)`
    ///      emits one merged bitcode blob.
    ///   3. `llc` / `lld` produce the native object + binary
    ///      against `libaxle_stdlib.a` (the static-archive half of
    ///      the stdlib artefact triple).
    ///
    /// Uses LLVM's in-process `Module::link_in_module` — the same
    /// thing `llvm-link` invokes — so no external tool is required
    /// on the machine running the compiler.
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
        let stdlib_module = inkwell::module::Module::parse_bitcode_from_buffer(
            &stdlib_mem,
            &context,
        )
        .map_err(|e| {
            vec![CodegenError::LlvmError {
                message: format!("failed to parse stdlib bitcode: {}", e),
            }]
        })?;

        user_module.link_in_module(stdlib_module).map_err(|e| {
            vec![CodegenError::LlvmError {
                message: format!("llvm-link failed: {}", e),
            }]
        })?;

        Ok(user_module.write_bitcode_to_memory().as_slice().to_vec())
    }

    /// Merge `N` precompiled bitcode blobs into one.
    ///
    /// Audit `AXLE_STDLIB_REFONTE.md` §5.6 — the stdlib's
    /// build-pipeline compiles each `.axle` module to an
    /// independent bitcode (one per `[Context](inkwell::context::Context)`)
    /// and then folds them into a single `stdlib.bc` artefact.
    /// Empty input returns an empty-but-valid bitcode module so
    /// callers don't have to special-case "no modules".
    pub fn merge_bitcodes(
        &self,
        bitcodes: &[&[u8]],
    ) -> Result<Vec<u8>, Vec<CodegenError>> {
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

    /// Compile a sema-annotated `Program` directly to a native binary.
    pub fn compile_ast_to_binary(
        &self,
        program: &Program,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        let context = Context::create();
        let mut codegen = self.codegen(&context);
        codegen.compile(program)?;
        self.finalize_to_binary(&context, &codegen, output)
    }

    /// Compile a [`TypedProgram`] directly to a native binary.
    pub fn compile_to_binary(
        &self,
        typed: &TypedProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        if let Some(hir) = &typed.hir {
            let context = Context::create();
            let module =
                crate::hir_codegen::compile_hir_to_module(hir, &context, &self.module_name)?;
            return self.finalize_module_to_binary(&context, &module, output);
        }
        let context = Context::create();
        let mut codegen = self.codegen(&context);
        codegen.load_typed_program(typed);
        codegen.compile(&typed.program)?;
        self.finalize_to_binary(&context, &codegen, output)
    }

    /// Build the underlying [`Codegen`] with this compiler's settings.
    fn codegen<'ctx>(&self, context: &'ctx Context) -> Codegen<'ctx> {
        match self.target.clone() {
            Some(target) => Codegen::with_target(context, &self.module_name, target),
            None => Codegen::new(context, &self.module_name),
        }
    }

    /// Verify + emit-binary for an already-compiled `Module` (HIR path).
    fn finalize_module_to_binary<'ctx>(
        &self,
        context: &'ctx Context,
        module: &inkwell::module::Module<'ctx>,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        module_to_binary(context, module, output).map_err(|e| {
            vec![CodegenError::LlvmError {
                message: format!("Failed to emit binary: {}", e),
            }]
        })
    }

    /// Shared verify + emit-binary step used by the `*_to_binary` paths.
    fn finalize_to_binary<'ctx>(
        &self,
        context: &'ctx Context,
        codegen: &Codegen<'ctx>,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        codegen.verify().map_err(|e| vec![e])?;
        module_to_binary(context, codegen.module(), output).map_err(|e| {
            vec![CodegenError::LlvmError {
                message: format!("Failed to emit binary: {}", e),
            }]
        })
    }
}
