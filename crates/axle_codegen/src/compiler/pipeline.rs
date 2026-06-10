//! Internal pipeline machinery behind [`Compiler`]: HIR → module
//! lowering, bitcode folding + post-link pruning, and the New Pass
//! Manager drive. Entry invariant: callers hold a configured
//! [`Compiler`]; exit invariant: the returned module carries the
//! pinned triple/layout and (when stdlib bitcode was merged) no dead
//! `Internal` stdlib bodies.

use super::Compiler;
use crate::error::llvm_err_vec as codegen_err_vec;
use crate::error::CodegenError;
use crate::post_link::{internalize_post_link, prune_dead_externals};
use axle_hir::stdlib_metadata::StdlibMetadata;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::targets::{CodeModel, RelocMode, Target, TargetMachine, TargetTriple};

impl Compiler {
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
    pub(super) fn prepare_user_module<'ctx>(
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
}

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
