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

/// Convenience helper for the repeated error-wrapping idiom.
fn codegen_err_vec(message: impl Into<String>) -> Vec<CodegenError> {
    vec![CodegenError::LlvmError {
        message: message.into(),
    }]
}

/// IR optimization level requested by the caller. `O0` skips every
/// IR pass and matches the legacy behaviour; the higher levels are
/// wired by the LLVM `PassManager` plumbing (see `compiler.rs`
/// pass pipeline) once that lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OptLevel {
    #[default]
    O0,
    O1,
    O2,
    O3,
    /// Optimise for size — equivalent to `-Os` in clang. Picked when
    /// binary footprint matters more than peak speed (small targets,
    /// embedded). LLVM still applies most performance passes but
    /// avoids those that grow code (loop unrolling, large inlining).
    Os,
    /// Aggressive size optimisation — equivalent to `-Oz`. Strictly
    /// smaller output than `Os` at the cost of speed.
    Oz,
}

impl OptLevel {
    /// Parse a numeric `-O` argument coming from the CLI. Values
    /// at or above 3 saturate to [`OptLevel::O3`] — clap doesn't
    /// constrain the input range, so a CLI typo (`-O 7`) is
    /// treated as "max optimisation" rather than a hard error.
    pub fn from_u8(level: u8) -> Self {
        match level {
            0 => Self::O0,
            1 => Self::O1,
            2 => Self::O2,
            _ => Self::O3,
        }
    }

    /// True when at least one IR optimization pass should run.
    pub fn enables_passes(self) -> bool {
        !matches!(self, Self::O0)
    }

    /// True when the level prioritises code size over speed
    /// (`-Os`/`-Oz`). Lets call sites flip on size-tuned passes
    /// (smaller inline thresholds, no aggressive unrolling) without
    /// hardcoding the variant list.
    pub fn is_size_optimised(self) -> bool {
        matches!(self, Self::Os | Self::Oz)
    }

    /// Map to LLVM's `OptimizationLevel` for the target machine's
    /// code-generation phase (instruction selection, scheduling).
    /// Distinct from the IR-pass pipeline driven by `run_ir_passes`:
    /// `-O3` should make BOTH the IR passes and the code-gen
    /// scheduler maximally aggressive, not just the IR passes.
    pub(crate) fn to_inkwell(self) -> inkwell::OptimizationLevel {
        match self {
            Self::O0 => inkwell::OptimizationLevel::None,
            Self::O1 => inkwell::OptimizationLevel::Less,
            // Os/Oz reuse the Default codegen tier (clang's
            // approach): the IR pipeline string carries the
            // size-vs-speed signal, the codegen scheduler is left
            // at -O2-ish behaviour to keep generated code sane.
            Self::O2 | Self::Os | Self::Oz => inkwell::OptimizationLevel::Default,
            Self::O3 => inkwell::OptimizationLevel::Aggressive,
        }
    }

    /// LLVM new-pass-manager pipeline spec (see `opt -passes=...`).
    /// `O0` returns `""` because `run_ir_passes` short-circuits
    /// before consulting the spec — kept consistent for type safety.
    /// Centralised here so the string survives only at the LLVM
    /// boundary, not as a magic literal at the call site.
    pub(crate) fn pass_pipeline_spec(self) -> &'static str {
        match self {
            Self::O0 => "",
            Self::O1 => "default<O1>",
            Self::O2 => "default<O2>",
            Self::O3 => "default<O3>",
            // LLVM's new-pass-manager exposes `default<Os>` /
            // `default<Oz>` shorthands that load the size-tuned
            // pipeline (drops loop-unroll, slim inlining, etc.).
            Self::Os => "default<Os>",
            Self::Oz => "default<Oz>",
        }
    }
}

/// On/off table for emitting LLVM-level optimisation hints
/// (metadata + attributes). Audit §7.4.
///
/// Constructors live ahead of their first call site (P1+), so the
/// `unused` lint would otherwise fire — the struct is the public
/// surface the audit's later phases plug into.
///
/// Pinning every flag to `false` reproduces today's behaviour: nothing
/// in `optimization/` actually flips them on yet (P1+ does). The struct
/// lives so call sites can already accept it without further churn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetadataFlags {
    pub tbaa: bool,
    pub range: bool,
    pub invariant_load: bool,
    pub nonnull_load: bool,
    pub align: bool,
    pub lifetime: bool,
    pub branch_weights: bool,
    pub fast_math: bool,
}

#[allow(dead_code)] // Audited for future use — wired in P1+.
impl MetadataFlags {
    /// Every flag off — exact pre-refonte behaviour.
    pub const fn all_off() -> Self {
        Self {
            tbaa: false,
            range: false,
            invariant_load: false,
            nonnull_load: false,
            align: false,
            lifetime: false,
            branch_weights: false,
            fast_math: false,
        }
    }

    /// Audit §7.4 preset for a given `OptLevel`. P0.3 keeps the table
    /// fully off so this commit is iso-comportement; later phases will
    /// populate the higher levels here.
    pub fn for_opt_level(_level: OptLevel) -> Self {
        Self::all_off()
    }
}

#[cfg(test)]
mod opt_level_tests {
    use super::*;

    /// `from_u8` covers the 0..=3 range exactly; values above 3
    /// saturate to `O3`. Documented as part of the public CLI
    /// contract — `-O 9` shouldn't reject the build, it should
    /// just be `-O 3`.
    #[test]
    fn from_u8_maps_canonical_levels() {
        assert_eq!(OptLevel::from_u8(0), OptLevel::O0);
        assert_eq!(OptLevel::from_u8(1), OptLevel::O1);
        assert_eq!(OptLevel::from_u8(2), OptLevel::O2);
        assert_eq!(OptLevel::from_u8(3), OptLevel::O3);
    }

    #[test]
    fn from_u8_saturates_above_three() {
        assert_eq!(OptLevel::from_u8(4), OptLevel::O3);
        assert_eq!(OptLevel::from_u8(255), OptLevel::O3);
    }

    #[test]
    fn enables_passes_is_off_only_at_o0() {
        assert!(!OptLevel::O0.enables_passes());
        assert!(OptLevel::O1.enables_passes());
        assert!(OptLevel::O2.enables_passes());
        assert!(OptLevel::O3.enables_passes());
        // Size-tuned levels still run the IR pipeline.
        assert!(OptLevel::Os.enables_passes());
        assert!(OptLevel::Oz.enables_passes());
    }

    #[test]
    fn is_size_optimised_only_for_os_oz() {
        assert!(!OptLevel::O0.is_size_optimised());
        assert!(!OptLevel::O3.is_size_optimised());
        assert!(OptLevel::Os.is_size_optimised());
        assert!(OptLevel::Oz.is_size_optimised());
    }

    #[test]
    fn pass_pipeline_spec_known_for_size_levels() {
        assert_eq!(OptLevel::Os.pass_pipeline_spec(), "default<Os>");
        assert_eq!(OptLevel::Oz.pass_pipeline_spec(), "default<Oz>");
    }

    #[test]
    fn metadata_flags_all_off_default() {
        let flags = MetadataFlags::all_off();
        assert!(!flags.tbaa);
        assert!(!flags.range);
        assert!(!flags.invariant_load);
        assert!(!flags.nonnull_load);
        assert!(!flags.align);
        assert!(!flags.lifetime);
        assert!(!flags.branch_weights);
        assert!(!flags.fast_math);
        // for_opt_level mirrors all_off until P1+.
        assert_eq!(flags, MetadataFlags::for_opt_level(OptLevel::O3));
    }
}

/// Configuration for a single codegen run.
#[derive(Debug, Clone)]
pub struct Compiler {
    module_name: String,
    target: Option<TargetSpec>,
    /// Optional override for `StdlibMetadata`. `None` = use
    /// `StdlibMetadata::with_defaults()`. Lets forks that override
    /// `InternalRole::StringConcat` or ship custom stdlib modules
    /// feed their own metadata in without skipping `Compiler`.
    stdlib_meta: Option<StdlibMetadata>,
    opt_level: OptLevel,
}

impl Compiler {
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
            target: None,
            stdlib_meta: None,
            opt_level: OptLevel::O0,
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

    /// Run the LLVM optimisation pipeline on `module` according to
    /// `self.opt_level`. `O0` short-circuits — no passes run, no IR
    /// is touched.
    ///
    /// LLVM 18 has retired the legacy `PassManager` accessors
    /// (`add_promote_memory_to_register_pass`, …); only the New
    /// Pass Manager remains. We invoke it via
    /// `Module::run_passes("default<O…>", …)` which matches `opt
    /// -passes=default<O…>` exactly. The pipeline already covers
    /// every transform we want (mem2reg, instcombine, inlining,
    /// LICM, DSE, simplifycfg, GVN, loop-unroll, …) plus
    /// vectorisation we'd otherwise miss.
    fn run_ir_passes(&self, module: &inkwell::module::Module<'_>) -> Result<(), Vec<CodegenError>> {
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
        crate::hir_codegen::compile_hir_to_module_with_meta(hir, context, &self.module_name, meta)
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
            crate::binary::TargetCpu::Native
        } else {
            crate::binary::TargetCpu::Generic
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

    /// Compile user HIR and link against the supplied stdlib bitcode.
    ///
    /// Runs the IR-pass pipeline on the linked module so the user sees
    /// consistent optimisation across every entry point.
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
                |e| codegen_err_vec(crate::error::msg::failed_to_parse_stdlib_bitcode(e)),
            )?;

        user_module
            .link_in_module(stdlib_module)
            .map_err(|e| codegen_err_vec(crate::error::msg::llvm_link_failed(e)))?;

        // Run the IR pass pipeline AFTER linking so cross-module
        // inlining / inter-procedural opts can fire on the unified
        // module. No-op at -O0 (`run_ir_passes` short-circuits when
        // `opt_level.enables_passes()` is false).
        self.run_ir_passes(&user_module)?;

        Ok(user_module.write_bitcode_to_memory().as_slice().to_vec())
    }

    /// Merge N precompiled bitcode blobs into one.
    ///
    /// Same opt-pipeline policy as [`Self::link_with_stdlib`]: each
    /// input was already passed through `run_ir_passes` at the time
    /// it was emitted, but inter-module simplifications can still
    /// fire after linking. Running the pipeline once over the
    /// accumulator makes the merge output consistent with the
    /// single-module path.
    pub fn merge_bitcodes(&self, bitcodes: &[&[u8]]) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::create();
        let accumulator = context.create_module(&self.module_name);

        for (idx, bc) in bitcodes.iter().enumerate() {
            let name = format!("merge-input-{}", idx);
            let buf = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range(bc, &name);
            let module = inkwell::module::Module::parse_bitcode_from_buffer(&buf, &context)
                .map_err(|e| {
                    codegen_err_vec(crate::error::msg::failed_to_parse_bitcode(&name, e))
                })?;
            accumulator
                .link_in_module(module)
                .map_err(|e| codegen_err_vec(crate::error::msg::llvm_link_of_failed(&name, e)))?;
        }

        self.run_ir_passes(&accumulator)?;

        Ok(accumulator.write_bitcode_to_memory().as_slice().to_vec())
    }
}
