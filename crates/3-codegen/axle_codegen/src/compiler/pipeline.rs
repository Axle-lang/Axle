//! Internal pipeline machinery behind [`Compiler`]: HIR → module
//! lowering, the fold of foreign code (`fold.rs`) + post-link pruning, and
//! the New Pass Manager drive. Entry invariant: callers hold a configured
//! [`Compiler`]; exit invariant: the returned module carries the
//! pinned triple/layout and (when stdlib bitcode was merged) no dead
//! `Internal` stdlib bodies.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use axle_common::SimdCapabilities;
use axle_hir::stdlib_metadata::StdlibMetadata;

use axle_codegen_kernel::ir::Context;
use axle_codegen_kernel::machine::{
    self, Machine, MachineCache, MachineKey, PassPipeline, TargetMachineError,
};
use axle_codegen_kernel::module::{Module, ModuleLinkError};

use super::{alloc_stats, Compiler};
use crate::error::{llvm_err_vec as codegen_err_vec, msg, CodegenError};
use crate::post_link::{internalize_post_link, link_visible_symbols, prune_dead_externals};
use crate::target::{Arch, TargetSpec};
use crate::units::UnitPlan;
use crate::{hir_codegen, labels, post_link};

/// Whether a compile may tune for the machine it is running on.
///
/// A two-variant enum rather than a `bool`, because the answer names which way
/// safety runs at the one site that reads it, and `true` would not. `Refused`
/// is the conservative answer and the default: the target's portable baseline
/// costs the instructions a tight loop would have used, and `Allowed` on a
/// foreign target costs a `SIGILL` nothing reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HostTuning {
    Allowed,
    Refused,
}

impl Compiler {
    /// Lower HIR to a fresh module with stdlib metadata routed and
    /// per-fn `target-cpu` / `target-features` attrs sourced from
    /// [`Compiler::effective_cpu_attrs`]: the effective target's portable
    /// baseline by default, the host CPU only on an explicit
    /// `--target-cpu native` request against a host target, and an explicit
    /// `--target-cpu` / `--target-features` override where one was given.
    pub(crate) fn compile_module<'ctx>(
        &self,
        hir: &axle_hir::HirProgram,
        context: &'ctx Context,
        unit: &UnitPlan,
    ) -> Result<Module<'ctx>, Vec<CodegenError>> {
        // Entry-side mirror of sema's end-of-build check: a HirProgram
        // produced outside the sema pipeline (tests, alternate
        // front-ends) is re-validated here before any id is read as a
        // table index. Debug-only — zero release cost.
        #[cfg(debug_assertions)]
        hir.assert_well_formed();
        let default_meta;
        let meta = match &self.stdlib_meta {
            Some(m) => m,
            None => {
                default_meta = StdlibMetadata::with_defaults();
                &default_meta
            }
        };
        hir_codegen::compile_hir_to_module_with_meta_and_opts(
            hir,
            context,
            &self.module_name,
            meta,
            self.codegen_options(unit),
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
        unit: &UnitPlan,
    ) -> Result<Module<'ctx>, Vec<CodegenError>> {
        let module = self.compile_module(hir, context, unit)?;
        machine::pin_to_triple(&module, self.effective_target().triple());
        // Stamp the PIC/PIE-level module flags now that the relocation model is
        // known (skipped for a static build). The triple pin runs earlier, with
        // no relocation context, so it deliberately omits them.
        machine::pin_reloc_flags(&module, self.reloc_mode(), context.types());
        let stdlib_merged = !self.extra_bitcodes.is_empty();
        let visible = link_visible_symbols(hir, unit);
        self.fold_foreign_code(&module, context, &visible)?;
        // After **every** body is folded in — merged bitcodes and native leaves
        // — or a later fold reintroduces a reference the rename never saw. Still
        // before the pass pipeline, so the redirected declarations keep their
        // `allockind` / `alloc-family` attributes.
        if self.alloc_stats() {
            // Propagated, not counted: a table entry the module refuses leaves a
            // half-instrumented binary that looks exactly like a whole one and
            // reports fewer allocations than were made. A build that cannot
            // measure what it was asked to measure must fail, not shrug.
            alloc_stats::redirect_allocators(&module).map_err(|e| vec![CodegenError::from(e)])?;
        }
        prune_dead_externals(&module);
        // `internalize_post_link` lets `globaldce` drop pre-monomorphised stdlib
        // bodies the user never references, but only earns its keep when stdlib
        // bitcode was folded in: without that merge, demoting every user fn to
        // `Internal` would change the linkage of helpers the caller still wants.
        if stdlib_merged {
            internalize_post_link(&module, &visible);
            // Drop the pre-monomorphised stdlib / runtime bodies the user never
            // reaches, before the `default<O…>` pipeline: at `-O ≥ 2` the costly
            // passes then never process dead stdlib; below it the pipeline is
            // skipped, so this is the sole `globaldce`. Output is unchanged.
            self.strip_dead_globals(&module)?;
        }
        post_link::stamp_stack_probes(&module, &self.effective_target());
        // Unwind tables on every target: what makes a stack walk through the
        // emitted bodies possible in a crash dump and across an `extern "C"`
        // boundary. Stamped here, beside the probe, because a synthesised thunk
        // and a body folded in from a blob never went through a
        // declaration-time plan.
        post_link::stamp_unwind_tables(&module);
        // A folded runtime blob leaves its builder's `llvm.ident` behind, and
        // the module should name only the compiler that emitted it.
        module.rename_producer(labels::LL_IDENT_PRODUCER);
        // ELF only: put each defined symbol in its own section so the linker's
        // `--gc-sections` can drop an unreferenced one — the manual equivalent
        // of `-ffunction-sections`. Runs after internalize/globaldce, and never
        // on the reproducible `stdlib.bc` / `runtime.bc` blobs.
        if self.effective_target().is_linux() {
            post_link::apply_section_partitioning(&module);
        }
        // Every user-facing emit path (binary / ir / object / asm)
        // inherits this single verification: invalid-but-linkable IR
        // fails here as a typed `module_verify_failed` instead of an
        // opaque pass-manager / lld error (or a silent -O0 miscompile).
        verify_module(&module)?;
        Ok(module)
    }

    /// A generic (host-agnostic, CPU-untuned) target machine for the
    /// paths that must run passes without the host-CPU tuning
    /// `pass_target_machine` applies: `strip_dead_globals` and the `-O0`
    /// canonicalization. Generic = reproducible + safe for any effective
    /// target (no host-only feature stamped, so no cross-target `SIGILL`).
    ///
    /// Cached per thread in [`GENERIC_MACHINE_CACHE`]: constructing a
    /// `Machine` re-scrapes LLVM's subtarget info (not free), and
    /// this path runs on every `-O0` compile plus every stdlib-merged
    /// build — the parallel `axle_cli` integration-test harness alone
    /// drives many such calls per process. `Machine` is
    /// `!Send + !Sync + !Clone`, so the cache cannot be a process-wide
    /// `static` (and `unsafe impl Send` would be UB the moment two
    /// threads touch the same machine); a `thread_local!` of `Rc`s keeps
    /// the reuse within one thread, where sharing is always sound.
    fn generic_target_machine(&self) -> Result<Rc<Machine>, Vec<CodegenError>> {
        let key = MachineKey {
            triple: self.effective_target().triple().to_string(),
            // Generic by design: this machine drives target-independent
            // passes, so it must not inherit the host's tuning.
            cpu: String::new(),
            features: String::new(),
            opt: self.opt_level.to_machine(),
            reloc: self.reloc_mode(),
        };
        GENERIC_MACHINE_CACHE
            .with(|cache| {
                cache
                    .borrow_mut()
                    .get_or_try_build(key, machine::build_machine_for_key)
            })
            .map_err(|e| codegen_err_vec(pass_manager_machine_error(e)))
    }

    /// Run `globaldce` alone against a generic target machine, to drop
    /// unreferenced `Internal` definitions when the full optimisation
    /// pipeline (which would otherwise do it) is not run. Kept minimal:
    /// the only goal is to stop dead stdlib bodies reaching object emit.
    fn strip_dead_globals(&self, module: &Module<'_>) -> Result<(), Vec<CodegenError>> {
        let machine = self.generic_target_machine()?;
        machine::run_pipeline(module, &machine, PassPipeline::plain("globaldce"))
            .map_err(|e| vec![CodegenError::from(e)])
    }

    /// Build the configured target machine — the CPU/feature pair
    /// [`Compiler::effective_cpu_attrs`] answers — or `None` below `-O2`, so
    /// callers run the canonicalisation spec on a generic machine instead and
    /// emit through `module_to_binary_with_cpu`, which keeps unoptimised output
    /// reproducible across hosts.
    pub(crate) fn pass_target_machine(&self) -> Result<Option<Machine>, Vec<CodegenError>> {
        if !self.opt_level.runs_optimiser() {
            return Ok(None);
        }
        let (cpu, features) = self.effective_cpu_attrs();
        machine::build_machine(
            self.effective_target().triple(),
            cpu.as_deref().unwrap_or(""),
            features.as_deref().unwrap_or(""),
            self.opt_level.to_machine(),
            self.reloc_mode(),
        )
        .map(Some)
        .map_err(|e| codegen_err_vec(pass_manager_machine_error(e)))
    }

    /// Run the pass pipeline for the current level.
    ///
    /// `Some(machine)` is the configured machine from `pass_target_machine`
    /// (`-O ≥ 2`, `runs_optimiser()`) — the full `default<O…>` pipeline.
    /// `None` is below it: the canonicalisation spec
    /// (`always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`) runs on a
    /// *generic* machine, promoting the binding's alloca/store traffic and
    /// folding the call sites the cost model keeps at `-O1`, and at `-O0` the
    /// spec is empty and nothing runs. Both funnel through
    /// `machine::run_pipeline`, which reads the level's spec.
    pub(crate) fn run_passes(
        &self,
        module: &Module<'_>,
        machine: Option<&Machine>,
    ) -> Result<(), Vec<CodegenError>> {
        match machine {
            Some(machine) => self.run_pipeline(module, machine),
            None => {
                let machine = self.generic_target_machine()?;
                self.run_pipeline(module, &machine)
            }
        }
    }

    /// Run the level's `pass_pipeline_spec` against `machine`, plus the
    /// pass-manager options not carried by the `default<O…>` spec
    /// (`mergefunc` from `O2` up, on monomorphised generic bodies).
    fn run_pipeline(
        &self,
        module: &Module<'_>,
        machine: &Machine,
    ) -> Result<(), Vec<CodegenError>> {
        // `-O0` names no pass at all, and the pass manager refuses an empty
        // pipeline string rather than accepting it as a no-op — so the level
        // that runs nothing must not call it.
        if !self.opt_level.runs_ir_pipeline() {
            return Ok(());
        }
        machine::run_pipeline(module, machine, self.opt_level.pipeline())
            .map_err(|e| vec![CodegenError::from(e)])?;
        // The pipeline is the last stage that can contradict a function's
        // declared shape (inferred `noreturn`, a Windows personality), so the
        // invariants are re-asserted on its output, not before it runs.
        post_link::normalize_module_attrs(module);
        Ok(())
    }

    /// Whether this compile may tune for the machine it is running on.
    ///
    /// `Allowed` only when the caller asked for it explicitly
    /// ([`Compiler::with_native_tuning`], set by `--target-cpu native`) **and**
    /// the effective target is the host. The host CPU name and feature string
    /// (`+avx512f`, …) describe the machine running the compiler; handing them
    /// to a cross-compile target tells the backend to emit instructions the
    /// *target* CPU may not implement — a `SIGILL` on the target, at runtime,
    /// with no diagnostic anywhere in the build. So a build that names no CPU
    /// is `Refused` and gets the target's portable baseline instead.
    ///
    /// The two machines that read a CPU choice — the pass/emit machine and the
    /// per-fn attribute pair — both read this answer through
    /// [`Compiler::effective_cpu_attrs`], so the question is asked once rather
    /// than derived twice.
    pub(super) fn host_tuning(&self) -> HostTuning {
        if self.native_tuning && self.effective_target() == TargetSpec::host() {
            HostTuning::Allowed
        } else {
            HostTuning::Refused
        }
    }

    /// The CPU/feature attribute pair a build gets on an axis no explicit
    /// `--target-cpu` / `--target-features` named: the host's when the build
    /// asked to tune for it ([`Compiler::host_tuning`]), otherwise the effective
    /// target's portable baseline — at **every** optimisation level, so an `-O2`
    /// artefact is no more host-bound than an `-O0` one.
    fn default_cpu_attrs(&self) -> (Option<String>, Option<String>) {
        match self.host_tuning() {
            HostTuning::Allowed => host_cpu_attrs(),
            HostTuning::Refused => baseline_cpu_attrs(self.effective_target().arch),
        }
    }

    /// CPU + feature attribute pair the emit paths actually use, in priority
    /// order: an explicit `--target-cpu` names the CPU axis and an explicit
    /// `--target-features` the feature axis, each winning its axis
    /// unconditionally and falling back to [`Self::default_cpu_attrs`] where it
    /// names nothing. No branch renders `(None, None)`: the baseline is what
    /// keeps the no-flag build portable without dropping the CPU choice.
    pub(super) fn effective_cpu_attrs(&self) -> (Option<String>, Option<String>) {
        let default = self.default_cpu_attrs();
        if self.target_cpu.is_none() && self.target_features.is_none() {
            return default;
        }
        (
            self.target_cpu.clone().or(default.0),
            self.target_features.clone(),
        )
    }

    /// The SIMD capabilities of the code this compiler will emit: derived from
    /// the very CPU/feature pair [`Self::effective_cpu_attrs`] stamps on every
    /// function, so the lane widths and the FMA licence sema plans against are
    /// the ones the target executes — never the build machine's, unless the
    /// build asked to be tuned for it.
    pub fn simd_capabilities(&self) -> SimdCapabilities {
        let (cpu, features) = self.effective_cpu_attrs();
        SimdCapabilities::from_target(
            self.effective_target().arch,
            cpu.as_deref(),
            features.as_deref(),
        )
    }
}

/// Map a kernel [`ModuleLinkError`](axle_codegen_kernel::module::ModuleLinkError)
/// onto the linker diagnostic factories, preserving both the
/// parse-vs-link distinction and the blob's `name` (the kernel carries
/// the LLVM detail but not the back-end's message wording — CONV-008).
pub(crate) fn module_link_error(name: &str, e: ModuleLinkError) -> String {
    match e {
        ModuleLinkError::Parse(detail) => msg::failed_to_parse_bitcode(name, detail),
        ModuleLinkError::Link(detail) => msg::llvm_link_of_failed(name, detail),
    }
}

/// Map a kernel [`TargetMachineError`](axle_codegen_kernel::machine::TargetMachineError)
/// onto the pass-manager diagnostic factories: an unresolved triple and
/// an unavailable machine surface as distinct user-facing messages.
fn pass_manager_machine_error(e: TargetMachineError) -> String {
    match e {
        TargetMachineError::UnknownTriple(detail) => {
            msg::pass_manager_target_resolution_failed(detail)
        }
        TargetMachineError::MachineUnavailable => {
            msg::pass_manager_target_machine_failed().to_string()
        }
    }
}

/// Run `module.verify()` and map a failure to a typed
/// [`CodegenError`]. Used by `compile_hir_to_bitcode` (the bitcode
/// folded into other modules must be structurally valid before it
/// leaves codegen) and by `prepare_user_module`, so every user-facing
/// emit path (binary / ir / object / asm) is verified too.
pub(super) fn verify_module(module: &Module<'_>) -> Result<(), Vec<CodegenError>> {
    module
        .verify()
        .map_err(|errors| codegen_err_vec(msg::module_verify_failed(errors.to_string())))
}

thread_local! {
    /// Per-thread memo of the generic target machines
    /// [`Compiler::generic_target_machine`] has already built. The reuse
    /// mechanism (linear-scan `Vec`, `Rc` sharing, cache-or-build) lives
    /// in the kernel's [`MachineCache`](axle_codegen_kernel::machine::MachineCache);
    /// a `thread_local!` keeps it per thread because `Machine` is
    /// `!Send + !Sync`, so a process-wide `static` would be unsound.
    static GENERIC_MACHINE_CACHE: RefCell<MachineCache> =
        const { RefCell::new(MachineCache::new()) };
}

/// Host CPU + feature attribute pair, cached for the process lifetime.
/// Consulted by `default_cpu_attrs` for both the per-fn attrs
/// (`compile_module`) and the machine ctor (`pass_target_machine`); the
/// LLVM scrape isn't free, so amortising the callers behind one cache
/// matters in long-running consumers (LSP, test harnesses driving many
/// compiles).
fn host_cpu_attrs() -> (Option<String>, Option<String>) {
    static CACHE: OnceLock<(Option<String>, Option<String>)> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let (cpu, feats) = machine::host_cpu();
            (
                if cpu.is_empty() { None } else { Some(cpu) },
                if feats.is_empty() { None } else { Some(feats) },
            )
        })
        .clone()
}

/// The effective target's portable baseline attribute pair — the CPU name the
/// architecture's baseline names (`x86-64-v2` / `generic`), no feature string. Each
/// empty half becomes `None`, so nothing is stamped for it.
fn baseline_cpu_attrs(arch: Arch) -> (Option<String>, Option<String>) {
    let (cpu, features) = machine::baseline_cpu(arch);
    (
        if cpu.is_empty() { None } else { Some(cpu) },
        if features.is_empty() {
            None
        } else {
            Some(features)
        },
    )
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::Context;

    use super::{verify_module, Compiler};
    use crate::target::{Arch, Platform, TargetSpec};

    fn x86_compiler() -> Compiler {
        Compiler::new("simd_caps_test").with_target(TargetSpec::new(Platform::Linux, Arch::X86_64))
    }

    /// The default build targets the portable baseline whatever machine
    /// compiles it: 128-bit lanes, no AVX, no FMA.
    #[test]
    fn test_simd_capabilities_default_build_is_the_portable_baseline() {
        let caps = x86_compiler().simd_capabilities();
        assert_eq!(caps.max_lane_bits(), 128);
        assert!(!caps.has_avx2 && !caps.has_fma);
    }

    #[test]
    fn test_simd_capabilities_explicit_cpu_and_features_follow_the_target() {
        let v3 = x86_compiler().with_target_cpu_attrs(Some("x86-64-v3".to_string()), None);
        assert!(v3.simd_capabilities().has_fma);
        assert_eq!(v3.simd_capabilities().max_lane_bits(), 256);
        let widened = x86_compiler().with_target_cpu_attrs(None, Some("+avx2".to_string()));
        assert_eq!(widened.simd_capabilities().max_lane_bits(), 256);
    }

    /// A cross-compile never inherits the host's features, even when the build
    /// asked to be tuned for the host.
    #[test]
    fn test_simd_capabilities_native_tuning_on_a_foreign_target_stays_baseline() {
        let foreign = if TargetSpec::host().arch == Arch::X86_64 {
            Arch::Aarch64
        } else {
            Arch::X86_64
        };
        let compiler = Compiler::new("simd_caps_foreign")
            .with_target(TargetSpec::new(Platform::Linux, foreign))
            .with_native_tuning(true);
        let caps = compiler.simd_capabilities();
        assert_eq!(caps.max_lane_bits(), 128);
    }

    /// A second call with the same `(triple, opt, reloc)` key must hit
    /// the thread-local cache — the very allocation the first call
    /// built, not a freshly-scraped `Machine` — proving the cache
    /// actually short-circuits the expensive LLVM subtarget lookup
    /// rather than merely compiling.
    #[test]
    fn test_generic_target_machine_reuses_the_cached_allocation() {
        let compiler = Compiler::new("generic_machine_cache_test").with_target(TargetSpec::host());
        let first = compiler
            .generic_target_machine()
            .expect("the host triple must resolve to a generic target machine");
        let second = compiler
            .generic_target_machine()
            .expect("the host triple must resolve to a generic target machine");
        assert!(
            Rc::ptr_eq(&first, &second),
            "second call must hit the thread-local cache instead of rebuilding"
        );
    }

    /// A structurally valid module (one function, one terminated
    /// block) must pass `verify_module` — the gate every user-facing
    /// emit path inherits via `prepare_user_module` must stay
    /// transparent for valid IR.
    #[test]
    fn test_verify_module_valid_module_returns_ok() {
        let ctx = Context::new();
        let module = ctx.open_module("verify_ok");
        let fn_ty = FnParams::new().fn_type_void(ctx.types());
        let f = module.declare_function("f", fn_ty, None);
        let builder = ctx.open_builder();
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);
        builder.ir().ret(None).expect("ret must build");

        assert!(
            verify_module(&module).is_ok(),
            "valid IR must pass the shared verification gate"
        );
    }

    /// A basic block without a terminator is invalid-but-linkable IR —
    /// exactly the shape `verify_module` exists to catch. It must
    /// surface as a typed `CodegenError`, not reach the pass manager /
    /// lld as an opaque failure or a silent -O0 miscompile.
    #[test]
    fn test_verify_module_block_without_terminator_returns_error() {
        let ctx = Context::new();
        let module = ctx.open_module("verify_bad");
        let fn_ty = FnParams::new().fn_type_void(ctx.types());
        let f = module.declare_function("f", fn_ty, None);
        let builder = ctx.open_builder();
        let _entry = builder.ir().append_in(f, "entry");

        assert!(
            verify_module(&module).is_err(),
            "a block with no terminator must fail the verification gate"
        );
    }
}
