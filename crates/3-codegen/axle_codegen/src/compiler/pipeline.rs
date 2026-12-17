//! Internal pipeline machinery behind [`Compiler`]: HIR → module lowering,
//! the fold of foreign code (`fold.rs`) plus post-link pruning, and the New
//! Pass Manager drive.
//!
//! Entry: a configured [`Compiler`]. Exit: a module with the pinned
//! triple/layout and, when stdlib bitcode was merged, no dead `Internal`
//! stdlib bodies.

use std::cell::RefCell;
use std::rc::Rc;

use axle_hir::program::HirProgram;

use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::machine::{
    self, CpuNameFault, Features, Machine, MachineCache, MachineKey, PassPipeline,
    TargetMachineError,
};
use axle_codegen_llvm_kernel::module::{Module, ModuleLinkError};
use axle_codegen_lowering::error::{emit_err, llvm_err_vec as codegen_err_vec, CodegenError};
use axle_codegen_lowering::labels;
use axle_codegen_lowering::units::UnitPlan;
use axle_codegen_lowering::ProgramLowering;

use super::machine_level::MachineLevel;
use super::{alloc_stats, Compiler};
use crate::binary::{MachineSource, TargetCpu};
use crate::error::msg;
use crate::post_link::{self, internalize_post_link, link_visible_symbols, prune_dead_externals};

/// The machine a level's passes run on.
///
/// An enum rather than an optional machine: the absent case is a decision of
/// its own, with a pipeline and an emit path, and `None` would name neither.
pub(crate) enum PassMachine {
    /// From `-O2`: the machine built for the build's CPU and features. The
    /// `default<O…>` pipeline runs on it and the object is emitted through it.
    Tuned(Machine),
    /// Below `-O2`: no machine is tuned. The canonicalisation spec runs on the
    /// generic machine and the object is emitted for the generic CPU, which
    /// keeps that output the same on every host.
    Generic,
}

impl Compiler {
    /// Refuse an explicit CPU name that is no processor of the target, before
    /// any function is stamped with it.
    ///
    /// LLVM aborts the process on such a name, at the first machine it builds
    /// or, below `-O2`, when the backend reads the per-function attribute — so
    /// the refusal has to precede both, and this is the door every user-facing
    /// compile passes through.
    fn check_target_cpu(&self) -> Result<(), Vec<CodegenError>> {
        let Some(cpu) = self.target_cpu.as_deref() else {
            return Ok(());
        };

        match CpuNameFault::as_processor_of(cpu, self.effective_target().arch) {
            None => Ok(()),
            Some(fault) => Err(vec![emit_err(msg::invalid_target_cpu(cpu, fault))]),
        }
    }

    /// Refuse an explicit `--target-features` entry the target has no feature
    /// for, before any function is stamped with the string.
    ///
    /// LLVM answers such an entry with a warning on stderr and builds without
    /// it, so a misspelling would cost the instructions the user asked for and
    /// the build would say nothing.
    fn check_target_features(&self) -> Result<(), Vec<CodegenError>> {
        let Some(list) = self.target_features.as_deref() else {
            return Ok(());
        };

        let features =
            target_features(self.effective_target().triple()).map_err(|why| vec![emit_err(why)])?;
        match features.refusal_of(list) {
            None => Ok(()),
            Some(refusal) => Err(vec![emit_err(msg::invalid_target_features(&refusal))]),
        }
    }

    /// Refuse a CPU or a feature string the target cannot take.
    ///
    /// A verdict on the build, not on a module or on the archives: the binary
    /// path asks it before it looks for them, the entry points that lower one
    /// module ask it themselves, and a split build asks it once before its
    /// units fan out, so a refusal is reported once however many units there
    /// are and no unit builds a machine only to repeat it.
    pub(crate) fn admit_target(&self) -> Result<(), Vec<CodegenError>> {
        self.check_target_cpu()?;
        self.check_target_features()
    }

    /// Lower HIR to a fresh module whose per-fn `target-cpu` /
    /// `target-features` attributes come from
    /// [`Compiler::effective_cpu_attrs`].
    pub(crate) fn compile_module<'ctx>(
        &self,
        hir: &HirProgram,
        context: &'ctx Context,
        unit: &UnitPlan,
    ) -> Result<Module<'ctx>, Vec<CodegenError>> {
        self.admit_target()?;
        self.lower_admitted_module(hir, context, unit)
    }

    /// [`Compiler::compile_module`] for a caller that has already asked
    /// [`Compiler::admit_target`].
    pub(crate) fn lower_admitted_module<'ctx>(
        &self,
        hir: &HirProgram,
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
    fn refuse_plan_wider_than_target(&self, hir: &HirProgram) -> Result<(), Vec<CodegenError>> {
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
        hir: &HirProgram,
        context: &'ctx Context,
        unit: &UnitPlan,
    ) -> Result<Module<'ctx>, Vec<CodegenError>> {
        self.admit_target()?;
        self.prepare_admitted_module(hir, context, unit)
    }

    /// [`Compiler::prepare_user_module`] for a caller that has already asked
    /// [`Compiler::admit_target`]: the units of a split build.
    pub(super) fn prepare_admitted_module<'ctx>(
        &self,
        hir: &HirProgram,
        context: &'ctx Context,
        unit: &UnitPlan,
    ) -> Result<Module<'ctx>, Vec<CodegenError>> {
        let module = self.lower_admitted_module(hir, context, unit)?;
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
            cpu: machine::UNNAMED_CPU.to_string(),
            features: machine::NO_FEATURES.to_string(),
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

    /// The machine this level's passes run on: tuned for the CPU/feature pair
    /// [`Compiler::effective_cpu_attrs`] answers from `-O2`
    /// (`runs_optimiser`), generic below.
    pub(crate) fn pass_target_machine(&self) -> Result<PassMachine, Vec<CodegenError>> {
        match self.opt_level.runs_optimiser() {
            true => self.tuned_machine().map(PassMachine::Tuned),
            false => Ok(PassMachine::Generic),
        }
    }

    /// A machine for the CPU/feature pair [`Compiler::effective_cpu_attrs`]
    /// answers.
    fn tuned_machine(&self) -> Result<Machine, Vec<CodegenError>> {
        let attrs = self.effective_cpu_attrs();
        machine::build_machine(
            self.effective_target().triple(),
            attrs.cpu.as_deref().unwrap_or(machine::UNNAMED_CPU),
            attrs.features.as_deref().unwrap_or(machine::NO_FEATURES),
            self.opt_level.to_machine(),
            self.reloc_mode(),
        )
        .map_err(|e| codegen_err_vec(pass_manager_machine_error(e)))
    }

    /// Run the level's pass pipeline on `passes`.
    ///
    /// On the tuned machine that is the full `default<O…>` pipeline. On the
    /// generic one it is the canonicalisation spec (`always-inline,inline,
    /// mem2reg,sroa,early-cse,simplifycfg`, `-O ≥ 1`), promoting the binding's
    /// alloca/store traffic and folding the call sites the cost model keeps; at
    /// `-O0` the spec is empty and nothing runs.
    pub(crate) fn run_passes(
        &self,
        module: &Module<'_>,
        passes: &PassMachine,
    ) -> Result<(), Vec<CodegenError>> {
        match passes {
            PassMachine::Tuned(machine) => self.run_pipeline(module, machine),
            PassMachine::Generic => {
                let machine = self.generic_target_machine()?;
                self.run_pipeline(module, &machine)
            }
        }
    }

    /// The machine an object is emitted through after `passes` ran: the tuned
    /// one itself, so the object is for the target the module was optimised
    /// for, or one built for the generic CPU.
    pub(crate) fn object_machine<'m>(&self, passes: &'m PassMachine) -> MachineSource<'m> {
        match passes {
            PassMachine::Tuned(machine) => MachineSource::Shared(machine),
            PassMachine::Generic => MachineSource::Build {
                cpu: TargetCpu::Generic,
                opt: self.opt_level.to_machine(),
                reloc: self.reloc_mode(),
            },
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

/// The features the backend of `triple` defines, or the diagnostic saying why
/// the target cannot be asked.
///
/// The one door to the feature table, so the refusal of a `--target-features`
/// entry and the listing `--target-features help` prints read the same set.
pub fn target_features(triple: &str) -> Result<Features, String> {
    Features::of(triple).map_err(pass_manager_machine_error)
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
        TargetMachineError::InvalidCpuName { name, fault } => msg::invalid_target_cpu(&name, fault),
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

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::machine::TargetMachineError;
    use axle_codegen_llvm_kernel::module::{Module, ModuleLinkError};

    use std::path::Path;

    use axle_common::target::{Arch, Platform, Target};

    use axle_hir::program::HirProgram;

    use axle_codegen_lowering::OptLevel;

    use super::{
        module_link_error, pass_manager_machine_error, verify_module, Compiler, PassMachine,
    };
    use crate::error::msg;

    /// A program sema shaped for AVX2 must not be lowered for a target that
    /// stays at the baseline: the refusal is the diagnostic that replaces an
    /// illegal instruction at run time.
    #[test]
    fn test_compile_module_refuses_a_program_planned_wider_than_the_target() {
        let mut hir = HirProgram::default();
        hir.set_planned_simd(axle_common::SimdCapabilities::from_feature_string("+avx2"));
        let context = axle_codegen_llvm_kernel::ir::Context::new();

        let x86_linux = Compiler::new("planned_simd_refusal").with_target(Target {
            os: Platform::Linux,
            arch: Arch::X86_64,
        });
        let refusal = x86_linux.compile_module(
            &hir,
            &context,
            &axle_codegen_lowering::units::UnitPlan::whole_program(),
        );

        assert!(refusal.is_err());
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
        assert!(matches!(machine, PassMachine::Generic));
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
        assert!(matches!(machine, PassMachine::Tuned(_)));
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
            .run_passes(&module, &PassMachine::Generic)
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

    /// A feature name given as the CPU is refused with the typed message, which
    /// names the option that takes features; a processor name and an unset CPU
    /// pass. Without the check, LLVM aborts the process on the first name.
    #[test]
    fn test_check_target_cpu_refuses_a_feature_name_and_accepts_a_processor() {
        let refused = Compiler::new("p")
            .with_target_cpu_attrs(Some("avx512".to_string()), None)
            .check_target_cpu()
            .expect_err("a feature name is not a processor");
        assert_eq!(refused.len(), 1);
        assert!(refused[0].to_string().contains("--target-features"));
        let accepted = Compiler::new("p")
            .with_target_cpu_attrs(Some("x86-64-v4".to_string()), None)
            .check_target_cpu();
        assert!(accepted.is_ok());
        assert!(Compiler::new("p").check_target_cpu().is_ok());
    }

    /// An unknown feature is refused with the typed message, which offers the
    /// family it may belong to; a known signed one and an unset string pass.
    /// Without the check LLVM only warns, and the build loses the feature.
    #[test]
    fn test_check_target_features_refuses_an_unknown_feature_and_accepts_a_known_one() {
        let refused = Compiler::new("p")
            .with_target_cpu_attrs(None, Some("+avx512".to_string()))
            .check_target_features()
            .expect_err("avx512 is a family, not a feature");
        assert_eq!(refused.len(), 1);
        let text = refused[0].to_string();
        assert!(text.contains("+avx512f"), "{text}");
        let accepted = Compiler::new("p")
            .with_target_cpu_attrs(None, Some("+avx2,+fma".to_string()))
            .check_target_features();
        assert!(accepted.is_ok());
        assert!(Compiler::new("p").check_target_features().is_ok());
    }

    /// The verdict on the target comes before the search for its archives, so
    /// the refusal does not depend on what the machine has built. The target is
    /// the one whose archives this host lacks: Linux archives on Windows,
    /// Windows archives elsewhere.
    #[test]
    fn test_compile_hir_to_binary_refuses_a_feature_before_looking_for_the_archives() {
        let foreign_os = match cfg!(windows) {
            true => Platform::Linux,
            false => Platform::Windows,
        };

        let refused = Compiler::new("p")
            .with_target(Target {
                os: foreign_os,
                arch: Arch::X86_64,
            })
            .with_target_cpu_attrs(None, Some("+avx512".to_string()))
            .compile_hir_to_binary(&HirProgram::default(), Path::new("unused"), None)
            .expect_err("avx512 is a family, not a feature");

        let text = refused[0].to_string();
        assert!(text.contains("+avx512f"), "{text}");
    }

    /// A misspelled processor is refused with the name it most likely meant.
    /// Without the check, LLVM ends the process when it emits the first function.
    #[test]
    fn test_check_target_cpu_refuses_a_misspelled_processor_and_names_the_closest() {
        let refused = Compiler::new("p")
            .with_target(Target {
                os: Platform::Linux,
                arch: Arch::X86_64,
            })
            .with_target_cpu_attrs(Some("haswel".to_string()), None)
            .check_target_cpu()
            .expect_err("`haswel` is no processor");
        assert_eq!(refused.len(), 1);
        assert!(refused[0].to_string().contains("`haswell`"), "{refused:?}");
    }
}
