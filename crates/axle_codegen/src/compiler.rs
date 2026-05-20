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

use crate::binary::{module_to_binary_with_cpu, TargetCpu};
use crate::error::CodegenError;
use crate::target::TargetSpec;
use axle_hir::stdlib_metadata::StdlibMetadata;
use inkwell::context::Context;
use std::path::Path;

use crate::error::llvm_err_vec as codegen_err_vec;

// OptLevel + MetadataFlags now live in `super::config`.
// Re-exported through `lib.rs::pub use config::*` for callers that
// import them from the crate root.
use crate::config::OptLevel;

/// Configuration for a single codegen run.
#[derive(Debug, Clone)]
pub struct Compiler {
    pub(crate) module_name: String,
    target: Option<TargetSpec>,
    /// Optional override for `StdlibMetadata`. `None` = use
    /// `StdlibMetadata::with_defaults()`. Lets forks that override
    /// `InternalRole::StringConcat` or ship custom stdlib modules
    /// feed their own metadata in without skipping `Compiler`.
    stdlib_meta: Option<StdlibMetadata>,
    opt_level: OptLevel,
    /// Off by default. Must stay off for the stdlib bitcode build —
    /// `link_in_module` renames Internal symbols and breaks the
    /// post-link user-side resolution against stdlib bodies.
    internal_linkage_default: bool,
}

impl Compiler {
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
            target: None,
            stdlib_meta: None,
            opt_level: OptLevel::O0,
            internal_linkage_default: false,
        }
    }

    pub fn with_target(mut self, target: TargetSpec) -> Self {
        self.target = Some(target);
        self
    }

    /// Override the `StdlibMetadata` used by codegen. Falls back to
    /// `StdlibMetadata::with_defaults()` when unset.
    pub fn with_stdlib(mut self, meta: StdlibMetadata) -> Self {
        self.stdlib_meta = Some(meta);
        self
    }

    /// Set the IR optimization level. Default `O0` keeps the
    /// pre-pass-pipeline behaviour byte-for-byte.
    pub fn with_opt_level(mut self, level: OptLevel) -> Self {
        self.opt_level = level;
        self
    }

    /// Read back the configured opt level — used by the codegen
    /// pass pipeline.
    pub fn opt_level(&self) -> OptLevel {
        self.opt_level
    }

    /// Stamp `Linkage::Internal` on every emitted user fn except
    /// `main` and `is_native` declarations. Off by default — the
    /// stdlib bitcode build must leave it off so `link_in_module`'s
    /// post-link resolution still binds user calls to the stdlib
    /// bodies. The CLI flips it on for end-user compiles.
    pub fn with_internal_linkage_default(mut self, on: bool) -> Self {
        self.internal_linkage_default = on;
        self
    }

    /// Run the LLVM optimisation pipeline on `module` according to
    /// `self.opt_level`. `O0` short-circuits — no passes run, no IR
    /// is touched.
    ///
    /// LLVM 18 has dropped the per-pass `PassManager` accessors
    /// (`add_promote_memory_to_register_pass`, …) in favour of the
    /// New Pass Manager. We invoke it via
    /// `Module::run_passes("default<O…>", …)` which mirrors
    /// `opt -passes=default<O…>` exactly. That pipeline already
    /// covers every transform we want (mem2reg, instcombine,
    /// inlining, LICM, DSE, simplifycfg, GVN, loop-unroll, …) plus
    /// vectorisation we'd otherwise miss.
    pub(crate) fn run_ir_passes(
        &self,
        module: &inkwell::module::Module<'_>,
    ) -> Result<(), Vec<CodegenError>> {
        if !self.opt_level.enables_passes() {
            return Ok(());
        }
        use inkwell::passes::PassBuilderOptions;
        use inkwell::targets::{CodeModel, RelocMode, Target, TargetMachine, TargetTriple};

        crate::ensure_llvm_targets_initialized();

        let triple = TargetTriple::create(self.effective_target().triple());
        let target = Target::from_triple(&triple).map_err(|e| {
            codegen_err_vec(crate::error::msg::pass_manager_target_resolution_failed(e))
        })?;
        // Use the host CPU + features when running the optimisation
        // pipeline. Without this, LLVM's
        // Loop / SLP vectorisers see vectorisation opportunities but
        // can't pick AVX2 / AVX-512 instructions because the target
        // machine declares "generic" capabilities. Reproducibility is
        // already covered by the binary-emit path: `module_to_binary`
        // honours `OptLevel` and falls back to `Generic` at -O0 (so
        // -O0 stays cross-host bit-identical).
        let cpu = TargetMachine::get_host_cpu_name().to_string();
        let features = TargetMachine::get_host_cpu_features().to_string();
        // Same opt_level on the pass-pipeline target machine as the
        // emit target machine — `-O3` should drive both stages
        // (instruction selection + scheduling) maximally, not have
        // the IR pass machine stuck at `Default`.
        let machine = target
            .create_target_machine(
                &triple,
                &cpu,
                &features,
                self.opt_level.to_inkwell(),
                RelocMode::PIC,
                CodeModel::Small,
            )
            .ok_or_else(|| {
                codegen_err_vec(crate::error::msg::pass_manager_target_machine_failed())
            })?;

        let passes = self.opt_level.pass_pipeline_spec();

        module
            .run_passes(passes, &machine, PassBuilderOptions::create())
            .map_err(|e| codegen_err_vec(crate::error::msg::pass_manager_pipeline_failed(e)))
    }

    /// Build the module through the explicit-metadata codegen entry
    /// point so every `Compiler` path observes
    /// [`Self::with_stdlib`]. Internal helper — factored out so the
    /// four entry points below don't duplicate the branch.
    pub(crate) fn compile_module<'ctx>(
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
        // Host CPU + features for per-fn `target-cpu`/`target-features`.
        // `-O0` stays empty so unoptimised builds remain reproducible.
        let (target_cpu, target_features) = if self.opt_level.enables_passes() {
            let cpu = inkwell::targets::TargetMachine::get_host_cpu_name().to_string();
            let feats = inkwell::targets::TargetMachine::get_host_cpu_features().to_string();
            (
                if cpu.is_empty() { None } else { Some(cpu) },
                if feats.is_empty() { None } else { Some(feats) },
            )
        } else {
            (None, None)
        };
        crate::hir_codegen::compile_hir_to_module_with_meta_and_opts(
            hir,
            context,
            &self.module_name,
            meta,
            crate::hir_codegen::CodegenOptions {
                internal_linkage_default: self.internal_linkage_default,
                target_cpu,
                target_features,
            },
        )
    }

    /// Resolve the effective target spec — the one set via
    /// [`Self::with_target`], falling back to [`TargetSpec::host`].
    /// Every codegen entry point routes through this so cross-compile
    /// honours `with_target`.
    fn effective_target(&self) -> TargetSpec {
        self.target.clone().unwrap_or_else(TargetSpec::host)
    }

    /// Compile a [`HirProgram`] to LLVM IR text.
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
        self.run_ir_passes(&module)?;
        Ok(module.print_to_string().to_string())
    }

    /// Compile a [`HirProgram`] directly to a native binary.
    pub fn compile_hir_to_binary(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        let target = self.effective_target();
        // Fail-fast: if `axle_stdlib.lib` / `axle_runtime.lib` are
        // missing, surface the typed `RuntimeLibNotFound` error before
        // burning a full LLVM codegen pass that would only blow up at
        // the linker step at the very end. Prevents the misleading
        // `LLVM error: Failed to emit binary: …` prefix that wrapped
        // file-not-found diagnostics in earlier versions.
        crate::binary::verify_runtime_libs_available(&target).map_err(|e| vec![e])?;

        let context = Context::create();
        let module = self.compile_module(hir, &context)?;
        self.run_ir_passes(&module)?;
        // Ask LLVM for the host CPU + features when the user opted
        // into optimisation. At O0 keep the
        // generic CPU so unoptimised builds remain reproducible
        // across machines.
        let cpu = if self.opt_level.enables_passes() {
            TargetCpu::Native
        } else {
            TargetCpu::Generic
        };
        module_to_binary_with_cpu(
            &context,
            &module,
            &target,
            cpu,
            self.opt_level.to_inkwell(),
            output,
        )
        .map_err(|e| codegen_err_vec(crate::error::msg::failed_to_emit_binary(e)))
    }

    /// Compile an [`axle_hir::HirProgram`] straight to LLVM bitcode.
    /// Entry point for the stdlib build pipeline.
    pub fn compile_hir_to_bitcode(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::create();
        let module = self.compile_module(hir, &context)?;
        self.run_ir_passes(&module)?;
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
                    codegen_err_vec(crate::error::msg::failed_to_create_dir(parent.display(), e))
                })?;
            }
        }
        std::fs::write(output, &bytes).map_err(|e| {
            codegen_err_vec(crate::error::msg::failed_to_write_file(output.display(), e))
        })
    }

    /// Compile HIR to a native assembly file (`.s`). Same target /
    /// CPU policy as `compile_hir_to_binary` (host CPU at -O ≥ 1,
    /// generic at -O0); the file_type is `Assembly` instead of
    /// `Object`.
    pub fn compile_hir_to_asm(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        self.compile_hir_to_target_file(hir, output, inkwell::targets::FileType::Assembly)
    }

    /// Compile HIR to a native object file (`.o` / `.obj`) without
    /// running the linker. Useful for `--emit=object` and as a
    /// building block for incremental linking workflows.
    pub fn compile_hir_to_object(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        self.compile_hir_to_target_file(hir, output, inkwell::targets::FileType::Object)
    }

    fn compile_hir_to_target_file(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
        file_type: inkwell::targets::FileType,
    ) -> Result<(), Vec<CodegenError>> {
        let target = self.effective_target();
        let context = Context::create();
        let module = self.compile_module(hir, &context)?;
        module.set_triple(&inkwell::targets::TargetTriple::create(target.triple()));
        self.run_ir_passes(&module)?;
        let cpu = if self.opt_level.enables_passes() {
            TargetCpu::Native
        } else {
            TargetCpu::Generic
        };
        if let Some(parent) = output.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    codegen_err_vec(crate::error::msg::failed_to_create_dir(parent.display(), e))
                })?;
            }
        }
        crate::binary::write_module_to_file(
            &module,
            output,
            file_type,
            cpu,
            self.opt_level.to_inkwell(),
        )
        .map_err(|e| vec![e])
    }
}

// Bitcode linking + multi-bitcode merge live in `super::linker`.
