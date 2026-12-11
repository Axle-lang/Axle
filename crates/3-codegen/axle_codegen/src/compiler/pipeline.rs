//! Internal pipeline machinery behind [`Compiler`]: HIR → module lowering,
//! the fold of foreign code (`fold.rs`) plus post-link pruning, and the New
//! Pass Manager drive.
//!
//! Entry: a configured [`Compiler`]. Exit: a module with the pinned
//! triple/layout and, when stdlib bitcode was merged, no dead `Internal`
//! stdlib bodies.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use axle_common::SimdCapabilities;

use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::machine::{
    self, Machine, MachineCache, MachineKey, PassPipeline, TargetMachineError,
};
use axle_codegen_llvm_kernel::module::{Module, ModuleLinkError};
use axle_codegen_lowering::error::{emit_err, llvm_err_vec as codegen_err_vec, CodegenError};
use axle_codegen_lowering::labels;
use axle_codegen_lowering::units::UnitPlan;
use axle_codegen_lowering::ProgramLowering;

use axle_common::target::{Arch, Target};

use super::machine_level::MachineLevel;
use super::{alloc_stats, Compiler};
use crate::error::msg;
use crate::post_link;
use crate::post_link::{internalize_post_link, link_visible_symbols, prune_dead_externals};

/// Whether a compile may tune for the machine it is running on.
///
/// `Refused` is the conservative answer: the target's portable baseline costs
/// the instructions a tight loop would have used, where `Allowed` on a foreign
/// target costs a `SIGILL` nothing reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HostTuning {
    /// The host CPU and features are used.
    Allowed,
    /// The target's portable baseline is used.
    Refused,
}

impl Compiler {
    /// Lower HIR to a fresh module whose per-fn `target-cpu` /
    /// `target-features` attributes come from
    /// [`Compiler::effective_cpu_attrs`].
    pub(crate) fn compile_module<'ctx>(
        &self,
        hir: &axle_hir::HirProgram,
        context: &'ctx Context,
        unit: &UnitPlan,
    ) -> Result<Module<'ctx>, Vec<CodegenError>> {
        // Mirror of sema's end-of-build check for a `HirProgram` built outside
        // the sema pipeline (tests, alternate front-ends), before any id is
        // read as a table index.
        #[cfg(debug_assertions)]
        hir.assert_well_formed();
        self.refuse_plan_wider_than_target(hir)?;
        ProgramLowering {
            hir,
            module_name: &self.module_name,
            metadata: &self.stdlib_meta,
            options: self.codegen_options(unit),
        }
        .lower(context)
    }

    /// Refuse a program sema planned for more SIMD than this build's target
    /// executes.
    ///
    /// Sema shapes loops to the lanes it was told the target has, and the
    /// functions are stamped with the instruction set this compiler resolved.
    /// A pair that disagrees would emit an instruction the machine lacks and
    /// fault at run time, so the disagreement is a diagnostic here.
    fn refuse_plan_wider_than_target(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<(), Vec<CodegenError>> {
        let offered = self.simd_capabilities();
        match offered.covers(hir.planned_simd) {
            true => Ok(()),
            false => Err(vec![emit_err(msg::planned_simd_exceeds_target(
                hir.planned_simd,
                offered,
            ))]),
        }
    }

    /// Lower HIR, pin triple and data layout, fold in the stdlib / runtime
    /// bitcodes and verify. Shared by every user-facing compile entry point;
    /// `compile_hir_to_bitcode` bypasses it because it builds the blobs the
    /// others fold in.
    pub(super) fn prepare_user_module<'ctx>(
        &self,
        hir: &axle_hir::HirProgram,
        context: &'ctx Context,
        unit: &UnitPlan,
    ) -> Result<Module<'ctx>, Vec<CodegenError>> {
        let module = self.compile_module(hir, context, unit)?;
        machine::pin_to_triple(&module, self.effective_target().triple());

        // The triple pin has no relocation context, so the PIC/PIE module
        // flags are stamped here (skipped for a static build).
        machine::pin_reloc_flags(&module, self.reloc_mode(), context.types());
        let stdlib_merged = !self.extra_bitcodes.is_empty();
        let visible = link_visible_symbols(hir, unit);
        self.fold_foreign_code(&module, context, &visible)?;

        // After every body is folded in, or a later fold reintroduces a
        // reference the rename never saw; before the pass pipeline, so the
        // redirected declarations keep their `allockind` / `alloc-family`
        // attributes.
        if self.alloc_stats() {
            // Propagated: a refused table entry would leave a half-instrumented
            // binary that reports fewer allocations than were made.
            alloc_stats::redirect_allocators(&module).map_err(|e| vec![CodegenError::from(e)])?;
        }
        prune_dead_externals(&module);

        // Only worth doing when stdlib bitcode was folded in: without that
        // merge, demoting every user fn to `Internal` would change the linkage
        // of helpers the caller still wants.
        if stdlib_merged {
            internalize_post_link(&module, &visible);
            self.hold_vector_kernels(&module);

            // Before the `default<O…>` pipeline, so at `-O ≥ 2` its costly
            // passes never process dead stdlib; the sub-`-O2` spec carries no
            // `globaldce`, so this is the only one there.
            self.strip_dead_globals(&module)?;
        }
        post_link::stamp_stack_probes(&module, &self.effective_target());

        // Unwind tables make a stack walk through the emitted bodies possible
        // in a crash dump and across an `extern "C"` boundary. Stamped here
        // because a synthesised thunk and a body folded in from a blob never
        // went through a declaration-time plan.
        post_link::stamp_unwind_tables(&module);

        // A folded runtime blob leaves its builder's `llvm.ident` behind.
        module.rename_producer(labels::LL_IDENT_PRODUCER);

        // ELF only: one section per defined symbol lets `--gc-sections` drop
        // an unreferenced one (`-ffunction-sections`). After internalize /
        // globaldce, and never on the reproducible stdlib / runtime blobs.
        if self.effective_target().is_linux() {
            post_link::apply_section_partitioning(&module);
        }

        // Invalid-but-linkable IR fails here as a typed
        // `module_verify_failed` rather than as an opaque pass-manager or lld
        // error, or a silent `-O0` miscompile.
        verify_module(&module)?;
        Ok(module)
    }

    /// A CPU-untuned target machine for the passes that must not inherit the
    /// host tuning `pass_target_machine` applies: `strip_dead_globals` and the
    /// sub-`-O2` canonicalisation. No host-only feature is stamped, so it is
    /// reproducible and cannot cause a cross-target `SIGILL`.
    ///
    /// Cached per thread in [`GENERIC_MACHINE_CACHE`]: building a `Machine`
    /// re-scrapes LLVM's subtarget info, and this path runs on every compile
    /// below `-O2` and every stdlib-merged build. `Machine` is
    /// `!Send + !Sync + !Clone`, so the reuse stays within one thread.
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

    /// Run `globaldce` alone on a generic machine, so dead `Internal` stdlib
    /// bodies are gone before the pass pipeline and object emit.
    fn strip_dead_globals(&self, module: &Module<'_>) -> Result<(), Vec<CodegenError>> {
        let machine = self.generic_target_machine()?;
        machine::run_pipeline(module, &machine, PassPipeline::plain("globaldce"))
            .map_err(|e| vec![CodegenError::from(e)])
    }

    /// The target machine for the CPU/feature pair
    /// [`Compiler::effective_cpu_attrs`] answers, or `None` below `-O2`
    /// (`runs_optimiser`): callers then run the canonicalisation spec on a
    /// generic machine and emit through `module_to_binary_with_cpu`, which
    /// keeps that output reproducible across hosts.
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

    /// Run the level's pass pipeline.
    ///
    /// `Some(machine)` is the configured machine from `pass_target_machine`
    /// (`-O ≥ 2`): the full `default<O…>` pipeline. `None` is below it: the
    /// canonicalisation spec (`always-inline,inline,mem2reg,sroa,early-cse,
    /// simplifycfg`, `-O ≥ 1`) runs on a generic machine, promoting the
    /// binding's alloca/store traffic and folding the call sites the cost model
    /// keeps; at `-O0` the spec is empty and nothing runs.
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

    /// Run the level's pipeline against `machine`, including the options the
    /// spec string does not carry (`mergefunc` from `O2` up).
    fn run_pipeline(
        &self,
        module: &Module<'_>,
        machine: &Machine,
    ) -> Result<(), Vec<CodegenError>> {
        // The pass manager refuses an empty pipeline string instead of
        // treating it as a no-op, and `-O0` names no pass.
        if !self.opt_level.runs_ir_pipeline() {
            return Ok(());
        }
        let level = self.opt_level.pipeline();
        let tail = self.tail_with_vector_kernels(module, level.tail);
        let pipeline = PassPipeline {
            tail: tail.as_deref(),
            ..level
        };
        machine::run_pipeline(module, machine, pipeline)
            .map_err(|e| vec![CodegenError::from(e)])?;
        self.settle_vector_kernels(module, machine)?;
        // The pipeline is the last stage that can contradict a function's
        // declared shape (inferred `noreturn`, a Windows personality).
        post_link::normalize_module_attrs(module);
        Ok(())
    }

    /// Whether this compile may tune for the machine it is running on.
    ///
    /// `Allowed` only when [`Compiler::with_native_tuning`] (`--target-cpu
    /// native`) was asked **and** the effective target is the host. The host
    /// CPU name and features (`+avx512f`, …) handed to a cross-compile target
    /// make the backend emit instructions the *target* CPU may not implement:
    /// a runtime `SIGILL` with no diagnostic in the build. Otherwise `Refused`,
    /// and the target's portable baseline applies.
    ///
    /// The pass/emit machine and the per-fn attribute pair both read this
    /// through [`Compiler::effective_cpu_attrs`], so it is asked once.
    pub(super) fn host_tuning(&self) -> HostTuning {
        if self.native_tuning.is_host() && self.effective_target() == Target::host() {
            HostTuning::Allowed
        } else {
            HostTuning::Refused
        }
    }

    /// The CPU/feature pair for an axis no explicit `--target-cpu` /
    /// `--target-features` named: the host's under
    /// [`Compiler::host_tuning`], otherwise the target's portable baseline at
    /// **every** optimisation level, so an `-O2` artefact is no more host-bound
    /// than an `-O0` one.
    fn default_cpu_attrs(&self) -> (Option<String>, Option<String>) {
        match self.host_tuning() {
            HostTuning::Allowed => host_cpu_attrs(),
            HostTuning::Refused => baseline_cpu_attrs(self.effective_target().arch),
        }
    }

    /// The CPU + feature pair the emit paths use: an explicit `--target-cpu`
    /// wins the CPU axis and an explicit `--target-features` the feature axis,
    /// each falling back to [`Self::default_cpu_attrs`] where it names nothing.
    pub(super) fn effective_cpu_attrs(&self) -> (Option<String>, Option<String>) {
        let default = self.default_cpu_attrs();
        if self.target_cpu.is_none() && self.target_features.is_none() {
            return default;
        }
        (
            self.target_cpu.clone().or(default.0),
            self.target_features.clone().or(default.1),
        )
    }

    /// The SIMD capabilities of the code this compiler emits, derived from the
    /// pair `Self::effective_cpu_attrs` stamps on every function, so the lane
    /// widths and FMA licence sema plans against are the target's — the build
    /// machine's only when the build asked to be tuned for it.
    pub fn simd_capabilities(&self) -> SimdCapabilities {
        let (cpu, features) = self.effective_cpu_attrs();
        SimdCapabilities::from_target(
            self.effective_target().arch,
            cpu.as_deref(),
            features.as_deref(),
        )
    }
}

/// Map a kernel [`ModuleLinkError`] onto the linker diagnostic factories,
/// keeping the parse-vs-link distinction and the blob's `name`. The kernel
/// carries the LLVM detail, not the message wording.
pub(crate) fn module_link_error(name: &str, e: ModuleLinkError) -> String {
    match e {
        ModuleLinkError::Parse(detail) => msg::failed_to_parse_bitcode(name, detail),
        ModuleLinkError::Link(detail) => msg::llvm_link_of_failed(name, detail),
    }
}

/// Map a kernel [`TargetMachineError`] onto the pass-manager diagnostics; an
/// unresolved triple and an unavailable machine stay distinct messages.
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

/// Verify `module`, mapping a failure to a typed [`CodegenError`]. The gate
/// for `compile_hir_to_bitcode` (blobs folded into other modules must be
/// structurally valid) and, through `prepare_user_module`, every user-facing
/// emit path.
pub(super) fn verify_module(module: &Module<'_>) -> Result<(), Vec<CodegenError>> {
    module
        .verify()
        .map_err(|errors| codegen_err_vec(msg::module_verify_failed(errors.to_string())))
}

thread_local! {
    /// Per-thread memo of [`Compiler::generic_target_machine`]'s machines; the
    /// reuse mechanism is the kernel's
    /// [`MachineCache`](axle_codegen_llvm_kernel::machine::MachineCache). Per thread
    /// because `Machine` is `!Send + !Sync`.
    static GENERIC_MACHINE_CACHE: RefCell<MachineCache> =
        const { RefCell::new(MachineCache::new()) };
}

/// The host CPU + feature pair, cached for the process lifetime: the LLVM
/// scrape is costly and long-running consumers (LSP, test harnesses) ask
/// repeatedly.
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

/// The target's portable baseline pair: the architecture's baseline CPU name
/// (`x86-64-v2` / `generic`) and its one feature correction
/// (`-fast-shld-rotate` on x86-64, nothing on AArch64). An empty half becomes
/// `None`, so nothing is stamped for it.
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

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::machine::TargetMachineError;
    use axle_codegen_llvm_kernel::module::{Module, ModuleLinkError};

    use axle_common::target::{Arch, Platform, Target};

    use axle_codegen_lowering::OptLevel;

    use super::{
        baseline_cpu_attrs, module_link_error, pass_manager_machine_error, verify_module, Compiler,
        HostTuning,
    };
    use crate::compiler::NativeTuning;
    use crate::error::msg;

    fn x86_compiler() -> Compiler {
        Compiler::new("simd_caps_test").with_target(Target {
            os: Platform::Linux,
            arch: Arch::X86_64,
        })
    }

    /// A program sema shaped for AVX2 must not be lowered for a target that
    /// stays at the baseline: the refusal is the diagnostic that replaces an
    /// illegal instruction at run time.
    #[test]
    fn test_compile_module_refuses_a_program_planned_wider_than_the_target() {
        let mut hir = axle_hir::HirProgram::default();
        hir.set_planned_simd(axle_common::SimdCapabilities::from_feature_string("+avx2"));
        let context = axle_codegen_llvm_kernel::ir::Context::new();

        let refusal = x86_compiler().compile_module(
            &hir,
            &context,
            &axle_codegen_lowering::units::UnitPlan::whole_program(),
        );

        assert!(refusal.is_err());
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
        let foreign = if Target::host().arch == Arch::X86_64 {
            Arch::Aarch64
        } else {
            Arch::X86_64
        };
        let compiler = Compiler::new("simd_caps_foreign")
            .with_target(Target {
                os: Platform::Linux,
                arch: foreign,
            })
            .with_native_tuning(NativeTuning::Host);
        let caps = compiler.simd_capabilities();
        assert_eq!(caps.max_lane_bits(), 128);
    }

    /// A second call with the same `(triple, opt, reloc)` key returns the
    /// first call's allocation, proving the cache short-circuits the LLVM
    /// subtarget lookup.
    #[test]
    fn test_generic_target_machine_reuses_the_cached_allocation() {
        let compiler = Compiler::new("generic_machine_cache_test").with_target(Target::host());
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

    /// A structurally valid module (one function, one terminated block) passes
    /// the gate every user-facing emit path inherits.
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

    /// A block without a terminator is invalid-but-linkable IR, the shape
    /// `verify_module` exists to catch as a typed `CodegenError` rather than
    /// an opaque pass-manager or lld failure.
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

    /// The architecture other than the host's, so a cross-target case is real on
    /// whatever machine runs the suite.
    fn foreign_arch() -> Arch {
        if Target::host().arch == Arch::X86_64 {
            Arch::Aarch64
        } else {
            Arch::X86_64
        }
    }

    /// A module holding one defined function that returns, so a pass has IR to
    /// leave alone or to change.
    fn module_with_a_returning_function(context: &Context) -> Module<'_> {
        let module = context.open_module("pipeline_fixture");
        let fn_ty = FnParams::new().fn_type_void(context.types());
        let f = module.declare_function("f", fn_ty, None);
        let builder = context.open_builder();
        let entry = builder.ir().append_in(f, "entry");
        builder.ir().position(entry);
        builder.ir().ret(None).expect("ret must build");
        module
    }

    /// A native build on a foreign target is refused: the host CPU would emit
    /// instructions the target may not implement.
    #[test]
    fn test_host_tuning_native_on_a_foreign_target_is_refused() {
        let compiler = Compiler::new("host_tuning_foreign")
            .with_target(Target {
                os: Platform::Linux,
                arch: foreign_arch(),
            })
            .with_native_tuning(NativeTuning::Host);
        assert_eq!(compiler.host_tuning(), HostTuning::Refused);
    }

    /// A native build on the host target is the one case that may use the host CPU.
    #[test]
    fn test_host_tuning_native_on_the_host_target_is_allowed() {
        let compiler = Compiler::new("host_tuning_host")
            .with_target(Target::host())
            .with_native_tuning(NativeTuning::Host);
        assert_eq!(compiler.host_tuning(), HostTuning::Allowed);
    }

    /// The default build is portable, so it never reads the host CPU even on the
    /// host target.
    #[test]
    fn test_host_tuning_default_build_is_refused_on_the_host_target() {
        let compiler = Compiler::new("host_tuning_default").with_target(Target::host());
        assert_eq!(compiler.host_tuning(), HostTuning::Refused);
    }

    /// An explicit `--target-cpu` names the CPU axis only: the feature axis keeps
    /// the target's baseline, as the documented fallback says.
    #[test]
    fn test_effective_cpu_attrs_explicit_cpu_keeps_the_baseline_features() {
        let (_, baseline_features) = baseline_cpu_attrs(Arch::X86_64);
        assert!(
            baseline_features.is_some(),
            "the x86-64 baseline carries a feature correction"
        );
        let compiler = Compiler::new("cpu_only")
            .with_target(Target {
                os: Platform::Linux,
                arch: Arch::X86_64,
            })
            .with_target_cpu_attrs(Some("x86-64-v3".to_string()), None);
        let (cpu, features) = compiler.effective_cpu_attrs();
        assert_eq!(cpu.as_deref(), Some("x86-64-v3"));
        assert_eq!(features, baseline_features);
    }

    /// An explicit `--target-features` names the feature axis only: the CPU keeps
    /// the target's baseline.
    #[test]
    fn test_effective_cpu_attrs_explicit_features_keep_the_baseline_cpu() {
        let (baseline_cpu, _) = baseline_cpu_attrs(Arch::X86_64);
        let compiler = Compiler::new("features_only")
            .with_target(Target {
                os: Platform::Linux,
                arch: Arch::X86_64,
            })
            .with_target_cpu_attrs(None, Some("+avx2".to_string()));
        let (cpu, features) = compiler.effective_cpu_attrs();
        assert_eq!(cpu, baseline_cpu);
        assert_eq!(features.as_deref(), Some("+avx2"));
    }

    /// Both axes named: each explicit value is the one stamped.
    #[test]
    fn test_effective_cpu_attrs_explicit_cpu_and_features_are_both_stamped() {
        let compiler = Compiler::new("both_axes")
            .with_target(Target {
                os: Platform::Linux,
                arch: Arch::X86_64,
            })
            .with_target_cpu_attrs(Some("x86-64-v4".to_string()), Some("+avx512f".to_string()));
        let (cpu, features) = compiler.effective_cpu_attrs();
        assert_eq!(cpu.as_deref(), Some("x86-64-v4"));
        assert_eq!(features.as_deref(), Some("+avx512f"));
    }

    /// The AArch64 baseline names a CPU and stamps no feature correction.
    #[test]
    fn test_baseline_cpu_attrs_aarch64_stamps_no_feature_correction() {
        let (_, features) = baseline_cpu_attrs(Arch::Aarch64);
        assert_eq!(features, None);
    }

    /// Below `-O2` no pass machine is built: the canonicalisation runs on the
    /// generic machine instead.
    #[test]
    fn test_pass_target_machine_below_o2_builds_no_machine() {
        let compiler = Compiler::new("below_o2")
            .with_target(Target::host())
            .with_opt_level(OptLevel::O1);
        let machine = compiler
            .pass_target_machine()
            .expect("the host triple resolves");
        assert!(machine.is_none());
    }

    /// From `-O2` the configured machine is built and handed to the pipeline.
    #[test]
    fn test_pass_target_machine_at_o2_builds_the_configured_machine() {
        let compiler = Compiler::new("at_o2")
            .with_target(Target::host())
            .with_opt_level(OptLevel::O2);
        let machine = compiler
            .pass_target_machine()
            .expect("the host triple resolves");
        assert!(machine.is_some());
    }

    /// At `-O0` the level names no pass, so the pipeline succeeds and leaves the
    /// module as it was emitted.
    #[test]
    fn test_run_passes_at_o0_succeeds_and_leaves_the_ir_as_emitted() {
        let compiler = Compiler::new("o0_passes")
            .with_target(Target::host())
            .with_opt_level(OptLevel::O0);
        let context = Context::new();
        let module = module_with_a_returning_function(&context);
        let before = module.ir_text();
        compiler
            .run_passes(&module, None)
            .expect("-O0 runs no pass");
        assert_eq!(module.ir_text(), before);
    }

    /// A blob that does not parse is reported through the parse factory, naming
    /// the blob.
    #[test]
    fn test_module_link_error_parse_maps_to_the_parse_factory() {
        let mapped = module_link_error("stdlib", ModuleLinkError::Parse("bad magic".to_string()));
        assert_eq!(mapped, msg::failed_to_parse_bitcode("stdlib", "bad magic"));
    }

    /// A blob that parses but does not link is reported through the link factory,
    /// not the parse one.
    #[test]
    fn test_module_link_error_link_maps_to_the_link_factory() {
        let mapped = module_link_error(
            "stdlib",
            ModuleLinkError::Link("duplicate symbol".to_string()),
        );
        assert_eq!(
            mapped,
            msg::llvm_link_of_failed("stdlib", "duplicate symbol")
        );
    }

    /// An unknown triple and an unavailable machine are different refusals, each
    /// with its own message.
    #[test]
    fn test_pass_manager_machine_error_keeps_each_refusal_distinct() {
        let unknown = pass_manager_machine_error(TargetMachineError::UnknownTriple(
            "bogus-triple".to_string(),
        ));
        let unavailable = pass_manager_machine_error(TargetMachineError::MachineUnavailable);
        assert_eq!(
            unknown,
            msg::pass_manager_target_resolution_failed("bogus-triple")
        );
        assert_eq!(unavailable, msg::pass_manager_target_machine_failed());
        assert_ne!(unknown, unavailable);
    }
}
