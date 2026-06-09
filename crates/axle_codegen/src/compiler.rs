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
use crate::config::OptLevel;
use crate::error::llvm_err_vec as codegen_err_vec;
use crate::error::CodegenError;
use crate::post_link::{internalize_post_link, prune_dead_externals};
use crate::target::TargetSpec;
use axle_hir::stdlib_metadata::StdlibMetadata;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::targets::{CodeModel, FileType, RelocMode, Target, TargetMachine, TargetTriple};
use std::path::Path;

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
    /// LLVM bitcode blobs to link into the user module before emit
    /// in `compile_hir_to_binary`. Used by the CLI to inject
    /// `axle_stdlib::STDLIB_BITCODE` + `axle_runtime::RUNTIME_BITCODE`
    /// so Axle-defined stdlib / runtime functions resolve at link
    /// time. Empty by default — keeps the stdlib self-compile
    /// pipeline unaffected.
    extra_bitcodes: Vec<&'static [u8]>,
    /// External libraries (and their search directories) to link
    /// beyond the runtime/system set — filled from the CLI
    /// `--link-lib` / `--lib-path` flags and the project manifest's
    /// `[link]` table. Empty by default. See [`binary::LinkConfig`].
    link_libs: Vec<String>,
    lib_paths: Vec<String>,
}

impl Compiler {
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
            target: None,
            stdlib_meta: None,
            opt_level: OptLevel::O0,
            internal_linkage_default: false,
            extra_bitcodes: Vec::new(),
            link_libs: Vec::new(),
            lib_paths: Vec::new(),
        }
    }

    /// Add an external library to link (e.g. `SDL2`), decorated per
    /// platform at link time (`/DEFAULTLIB:` / `-l`).
    pub fn with_link_lib(mut self, lib: impl Into<String>) -> Self {
        self.link_libs.push(lib.into());
        self
    }

    /// Add a directory to search for external libraries (`/LIBPATH:` /
    /// `-L`).
    pub fn with_lib_path(mut self, dir: impl Into<String>) -> Self {
        self.lib_paths.push(dir.into());
        self
    }

    /// The external-library link configuration assembled from
    /// `with_link_lib` / `with_lib_path`.
    fn link_config(&self) -> crate::binary::LinkConfig {
        crate::binary::LinkConfig {
            libs: self.link_libs.clone(),
            paths: self.lib_paths.clone(),
        }
    }

    /// Add a bitcode blob to link into the user module just before
    /// `compile_hir_to_binary` emits the object file. Used by the
    /// CLI to fold in `axle_stdlib::STDLIB_BITCODE` /
    /// `axle_runtime::RUNTIME_BITCODE` so Axle-defined stdlib
    /// bodies are visible to lld. `link_with_stdlib` already covers
    /// the test-only single-blob path; this setter is the
    /// production form. Empty blobs are no-ops at link time.
    pub fn with_extra_bitcode(mut self, bc: &'static [u8]) -> Self {
        if !bc.is_empty() {
            self.extra_bitcodes.push(bc);
        }
        self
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

    // ── Internal helpers ────────────────────────────────────────

    /// Effective target — `with_target` override, host fallback.
    fn effective_target(&self) -> TargetSpec {
        self.target.clone().unwrap_or_else(TargetSpec::host)
    }

    /// Lower HIR to a fresh module with stdlib metadata routed and
    /// per-fn `target-cpu` / `target-features` attrs sourced from the
    /// host (only at `-O ≥ 1`; `-O0` keeps the attrs empty for
    /// host-reproducible unoptimised builds).
    pub(crate) fn compile_module<'ctx>(
        &self,
        hir: &axle_hir::HirProgram,
        context: &'ctx Context,
    ) -> Result<Module<'ctx>, Vec<CodegenError>> {
        let default_meta;
        let meta = match &self.stdlib_meta {
            Some(m) => m,
            None => {
                default_meta = StdlibMetadata::with_defaults();
                &default_meta
            }
        };
        let (target_cpu, target_features) = if self.opt_level.enables_passes() {
            host_cpu_attrs()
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

    /// Lower HIR, pin triple + data layout, fold in stdlib / runtime
    /// bitcodes. Shared by every user-facing compile entry point;
    /// `compile_hir_to_bitcode` deliberately bypasses this (it builds
    /// the very blobs that user compiles later link against).
    fn prepare_user_module<'ctx>(
        &self,
        hir: &axle_hir::HirProgram,
        context: &'ctx Context,
    ) -> Result<Module<'ctx>, Vec<CodegenError>> {
        let module = self.compile_module(hir, context)?;
        crate::pin_module_layout(&module, self.effective_target().triple());
        let stdlib_merged = !self.extra_bitcodes.is_empty();
        self.link_extra_bitcodes(&module, context)?;
        prune_dead_externals(&module);
        // `internalize_post_link` exists to let `globaldce` drop
        // pre-monomorphised stdlib bodies the user never references.
        // It only earns its keep when stdlib bitcode was actually
        // folded in; without that merge, demoting every user fn to
        // `Internal` would silently change the linkage of helpers
        // the caller may still want externally visible.
        if stdlib_merged {
            internalize_post_link(&module);
            // At `-O ≥ 1` the `default<O…>` pipeline runs its own
            // `globaldce`, dropping the now-`Internal` stdlib bodies the
            // user never reaches. At `-O0` that pipeline is skipped, so
            // without this every compile would codegen + link the entire
            // folded stdlib bitcode (~400 KB) into the object — a fixed
            // per-compile tax that grows with each migrated stdlib module.
            // `globaldce` is target-independent, so a generic machine
            // suffices.
            if !self.opt_level.enables_passes() {
                self.strip_dead_globals(&module)?;
            }
        }
        Ok(module)
    }

    /// Run `globaldce` alone against a generic target machine, to drop
    /// unreferenced `Internal` definitions when the full optimisation
    /// pipeline (which would otherwise do it) is not run. Kept minimal:
    /// the only goal is to stop dead stdlib bodies reaching object emit.
    fn strip_dead_globals(&self, module: &Module<'_>) -> Result<(), Vec<CodegenError>> {
        let triple_str = self.effective_target().triple().to_string();
        crate::ensure_targets_for_triple(&triple_str);
        let triple = TargetTriple::create(&triple_str);
        let target = Target::from_triple(&triple).map_err(|e| {
            codegen_err_vec(crate::error::msg::pass_manager_target_resolution_failed(e))
        })?;
        let machine = target
            .create_target_machine(
                &triple,
                "",
                "",
                self.opt_level.to_inkwell(),
                RelocMode::PIC,
                CodeModel::Small,
            )
            .ok_or_else(|| {
                codegen_err_vec(crate::error::msg::pass_manager_target_machine_failed())
            })?;
        module
            .run_passes(
                "globaldce",
                &machine,
                inkwell::passes::PassBuilderOptions::create(),
            )
            .map_err(|e| codegen_err_vec(crate::error::msg::pass_manager_pipeline_failed(e)))
    }

    /// Fold every `extra_bitcodes` blob into `module` so passes see
    /// stdlib / runtime bodies (cross-module inlining, IPO) and lld
    /// finds every Axle-defined non-native fn at link time.
    fn link_extra_bitcodes<'ctx>(
        &self,
        module: &Module<'ctx>,
        context: &'ctx Context,
    ) -> Result<(), Vec<CodegenError>> {
        for (idx, bc) in self.extra_bitcodes.iter().enumerate() {
            let name = format!("extra-bitcode-{}", idx);
            let buf = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range(bc, &name);
            let extra = Module::parse_bitcode_from_buffer(&buf, context).map_err(|e| {
                codegen_err_vec(crate::error::msg::failed_to_parse_bitcode(&name, e))
            })?;
            module
                .link_in_module(extra)
                .map_err(|e| codegen_err_vec(crate::error::msg::llvm_link_of_failed(&name, e)))?;
        }
        Ok(())
    }

    /// Build the host-tuned target machine — `None` at `-O0` so
    /// callers short-circuit the pass run AND the emit-with-machine
    /// share path (`module_to_binary_with_cpu` then takes the legacy
    /// generic-CPU emit for reproducible unoptimised output).
    ///
    /// LLVM 18 dropped the per-pass `PassManager` accessors; we drive
    /// the New Pass Manager via `Module::run_passes("default<O…>")`,
    /// which covers mem2reg / instcombine / inlining / LICM / DSE /
    /// simplifycfg / GVN / loop-unroll / vectorisation in one shot.
    pub(crate) fn pass_target_machine(&self) -> Result<Option<TargetMachine>, Vec<CodegenError>> {
        if !self.opt_level.enables_passes() {
            return Ok(None);
        }
        let triple_str = self.effective_target().triple().to_string();
        crate::ensure_targets_for_triple(&triple_str);
        let triple = TargetTriple::create(&triple_str);
        let target = Target::from_triple(&triple).map_err(|e| {
            codegen_err_vec(crate::error::msg::pass_manager_target_resolution_failed(e))
        })?;
        let (cpu, features) = host_cpu_attrs();
        target
            .create_target_machine(
                &triple,
                cpu.as_deref().unwrap_or(""),
                features.as_deref().unwrap_or(""),
                self.opt_level.to_inkwell(),
                RelocMode::PIC,
                CodeModel::Small,
            )
            .map(Some)
            .ok_or_else(|| codegen_err_vec(crate::error::msg::pass_manager_target_machine_failed()))
    }

    /// Run the optimisation pipeline against `machine`. No-op when
    /// the caller passes `None` (i.e. `-O0`).
    pub(crate) fn run_passes(
        &self,
        module: &Module<'_>,
        machine: Option<&TargetMachine>,
    ) -> Result<(), Vec<CodegenError>> {
        let Some(machine) = machine else {
            return Ok(());
        };
        module
            .run_passes(
                self.opt_level.pass_pipeline_spec(),
                machine,
                inkwell::passes::PassBuilderOptions::create(),
            )
            .map_err(|e| codegen_err_vec(crate::error::msg::pass_manager_pipeline_failed(e)))
    }

    // ── Entry points ────────────────────────────────────────────

    /// Compile a [`HirProgram`] to LLVM IR text. Folds in every
    /// `extra_bitcodes` blob BEFORE optimisation so the IR matches
    /// what `compile_hir_to_binary` actually feeds the backend.
    pub fn compile_hir_to_ir_str(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<String, Vec<CodegenError>> {
        let context = Context::create();
        let module = self.prepare_user_module(hir, &context)?;
        self.run_passes(&module, self.pass_target_machine()?.as_ref())?;
        Ok(module.print_to_string().to_string())
    }

    /// Compile a [`HirProgram`] directly to a native binary.
    ///
    /// At `-O ≥ 1` the host-tuned target machine is built once and
    /// shared between the pipeline and the object emit so the
    /// expensive `create_target_machine` (~5-15 ms with host CPU +
    /// features) runs once per compile, not twice.
    pub fn compile_hir_to_binary(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        let target = self.effective_target();
        // Surface a typed `RuntimeLibNotFound` before burning a full
        // codegen pass that would only blow up at lld anyway.
        crate::binary::verify_runtime_libs_available(&target).map_err(|e| vec![e])?;

        let context = Context::create();
        let module = self.prepare_user_module(hir, &context)?;
        let machine = self.pass_target_machine()?;
        self.run_passes(&module, machine.as_ref())?;
        let link = self.link_config();
        let result = match machine {
            Some(m) => {
                crate::binary::module_to_binary_with_machine(&module, &target, &m, output, &link)
            }
            None => module_to_binary_with_cpu(
                &context,
                &module,
                &target,
                TargetCpu::Generic,
                self.opt_level.to_inkwell(),
                output,
                &link,
            ),
        };
        result.map_err(|e| codegen_err_vec(crate::error::msg::failed_to_emit_binary(e)))
    }

    /// Compile a [`HirProgram`] straight to LLVM bitcode. Entry point
    /// for the stdlib build pipeline — skips the bitcode link + the
    /// layout pin (this very call produces the blobs that user
    /// compiles later link against).
    pub fn compile_hir_to_bitcode(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::create();
        let module = self.compile_module(hir, &context)?;
        self.run_passes(&module, self.pass_target_machine()?.as_ref())?;
        Ok(module.write_bitcode_to_memory().as_slice().to_vec())
    }

    /// Compile HIR to bitcode and write to `output`.
    pub fn compile_hir_to_bitcode_file(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        let bytes = self.compile_hir_to_bitcode(hir)?;
        ensure_parent_dir(output)?;
        std::fs::write(output, &bytes).map_err(|e| {
            codegen_err_vec(crate::error::msg::failed_to_write_file(output.display(), e))
        })
    }

    /// Compile HIR to a native assembly file (`.s`).
    pub fn compile_hir_to_asm(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        self.compile_hir_to_target_file(hir, output, FileType::Assembly)
    }

    /// Compile HIR to a native object file (`.o` / `.obj`) — no
    /// linker. Useful for `--emit=object` and incremental-link flows.
    pub fn compile_hir_to_object(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        self.compile_hir_to_target_file(hir, output, FileType::Object)
    }

    fn compile_hir_to_target_file(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
        file_type: FileType,
    ) -> Result<(), Vec<CodegenError>> {
        let context = Context::create();
        let module = self.prepare_user_module(hir, &context)?;
        self.run_passes(&module, self.pass_target_machine()?.as_ref())?;
        ensure_parent_dir(output)?;
        let cpu = if self.opt_level.enables_passes() {
            TargetCpu::Native
        } else {
            TargetCpu::Generic
        };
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

// ── Module-local helpers ────────────────────────────────────────

/// Host CPU + feature attribute pair, cached for the process lifetime.
/// Called from both `compile_module` (per-fn attrs) and
/// `pass_target_machine` (machine ctor); the LLVM scrape isn't free,
/// so amortising the two callers behind one cache matters in
/// long-running consumers (LSP, test harnesses driving many compiles).
fn host_cpu_attrs() -> (Option<String>, Option<String>) {
    static CACHE: std::sync::OnceLock<(Option<String>, Option<String>)> =
        std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            let cpu = TargetMachine::get_host_cpu_name().to_string();
            let feats = TargetMachine::get_host_cpu_features().to_string();
            (
                if cpu.is_empty() { None } else { Some(cpu) },
                if feats.is_empty() { None } else { Some(feats) },
            )
        })
        .clone()
}

/// `mkdir -p` for an output path's parent — shared by every entry
/// point that writes a file. No-op when the parent is `.` (current
/// dir) or already exists.
fn ensure_parent_dir(output: &Path) -> Result<(), Vec<CodegenError>> {
    let Some(parent) = output.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(parent)
        .map_err(|e| codegen_err_vec(crate::error::msg::failed_to_create_dir(parent.display(), e)))
}

// Bitcode linking + multi-bitcode merge live in `super::linker`.
