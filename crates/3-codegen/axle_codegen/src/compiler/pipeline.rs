//! Internal pipeline machinery behind [`Compiler`]: HIR → module
//! lowering, bitcode folding + post-link pruning, and the New Pass
//! Manager drive. Entry invariant: callers hold a configured
//! [`Compiler`]; exit invariant: the returned module carries the
//! pinned triple/layout and (when stdlib bitcode was merged) no dead
//! `Internal` stdlib bodies.

use super::Compiler;
use crate::error::llvm_err_vec as codegen_err_vec;
use crate::error::CodegenError;
use crate::post_link::{internalize_post_link, link_visible_symbols, prune_dead_externals};
use crate::units::UnitPlan;
use axle_hir::stdlib_metadata::StdlibMetadata;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::targets::{TargetMachine, TargetTriple};
use std::cell::RefCell;
use std::rc::Rc;

impl Compiler {
    /// Lower HIR to a fresh module with stdlib metadata routed and
    /// per-fn `target-cpu` / `target-features` attrs sourced from the
    /// host — only where an LLVM pass pipeline runs (`-O ≥ 2`) AND the
    /// effective target is the host (`host_tuned_cpu_attrs`). Below that, and
    /// for a cross-compile target, the attrs stay empty (generic CPU) for
    /// portable codegen.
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
        let (target_cpu, target_features) = self.effective_cpu_attrs();
        crate::hir_codegen::compile_hir_to_module_with_meta_and_opts(
            hir,
            context,
            &self.module_name,
            meta,
            crate::hir_codegen::CodegenOptions {
                // A split build cannot stamp `internal` here: the symbol would
                // be invisible to the unit that calls it, and an `internal`
                // declaration of a body another unit owns is not valid IR.
                // `internalize_post_link` still internalises the merged stdlib.
                internal_linkage_default: self.internal_linkage_default && unit.is_whole_program(),
                target_cpu,
                target_features,
                opt_level: self.opt_level,
                // The magic-divisor leaf call is safe only where the leaf is
                // folded (host) AND the `{i64,i64}` return matches the target
                // ABI (SysV / AAPCS return it in registers; Win64 uses `sret`).
                runtime_div_magic_ok: self.effective_target() == crate::TargetSpec::host()
                    && !self.effective_target().is_windows(),
                // The module's triple and data layout are pinned from this
                // before the first instruction exists — see
                // `CodegenOptions::target`.
                target: Some(self.effective_target()),
                unit: unit.clone(),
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
        unit: &UnitPlan,
    ) -> Result<Module<'ctx>, Vec<CodegenError>> {
        let module = self.compile_module(hir, context, unit)?;
        crate::pin_module_layout(&module, self.effective_target().triple());
        // Stamp the PIC/PIE-level module flags now that the relocation
        // model is known (skipped for a static build). `pin_module_layout`
        // runs earlier without this context, so it deliberately omits them.
        crate::pin_reloc_flags(&module, self.reloc_mode());
        let stdlib_merged = !self.extra_bitcodes.is_empty();
        self.link_extra_bitcodes(&module, context)?;
        // Import native hot leaves as `available_externally` (gated to `-O ≥ 1`
        // on a host target inside the method) so `run_passes` inlines them.
        // Kept out of `extra_bitcodes` because those blobs are merged verbatim,
        // whereas these are also defined in the linked staticlib.
        self.import_native_ir(&module, context)?;
        // After **every** body has been folded in — the merged bitcodes above
        // and the native leaves just imported — so no later fold reintroduces a
        // reference the rename never saw. Placed before this, it misses the
        // leaves' own allocator calls: an inlined leaf such as
        // `axle_string_free` then frees buffers no counter ever sees, and the
        // tally reports a fraction of what the program did.
        //
        // Still before the pass pipeline, so the redirected declarations keep
        // carrying the `allockind` / `alloc-family` attributes LLVM reasons
        // about allocators through.
        if self.alloc_stats() {
            // Propagated, not counted: a table entry the module refuses leaves a
            // half-instrumented binary that looks exactly like a whole one and
            // reports fewer allocations than were made. A build that cannot
            // measure what it was asked to measure must fail, not shrug.
            axle_codegen_kernel::redirect::redirect_allocators(&module)
                .map_err(|e| vec![CodegenError::from(e)])?;
        }
        prune_dead_externals(&module);
        // `internalize_post_link` exists to let `globaldce` drop
        // pre-monomorphised stdlib bodies the user never references.
        // It only earns its keep when stdlib bitcode was actually
        // folded in; without that merge, demoting every user fn to
        // `Internal` would silently change the linkage of helpers
        // the caller may still want externally visible.
        if stdlib_merged {
            internalize_post_link(&module, &link_visible_symbols(hir, unit));
            // Drop the pre-monomorphised stdlib / runtime bodies the user
            // never reaches now — before the (later) `default<O…>` pipeline —
            // at every level. Where the LLVM pipeline runs (`-O ≥ 2`) this is
            // a compile-time win: the expensive inlining / vectorisation / LICM
            // passes never process the dead stdlib at all (the pipeline's
            // own end-of-run `globaldce` would drop it only *after* paying to
            // optimise it). Below that the pipeline is skipped entirely, so
            // this is the sole `globaldce` keeping that stdlib out of object
            // emit. Output is
            // unchanged either way — only the wasted pass work is removed.
            // `globaldce` is target-independent, so a generic machine suffices.
            self.strip_dead_globals(&module)?;
        }
        // ELF only: put each defined symbol in its own section so the
        // linker's `--gc-sections` (passed only for ELF) can drop an
        // unreferenced symbol's whole section — the manual equivalent of
        // `-ffunction-sections` inkwell 0.9 cannot request on the machine.
        // Runs after internalize/globaldce so it only tags the survivors,
        // and never on the reproducible `stdlib.bc` / `runtime.bc` blobs
        // (they bypass `prepare_user_module` via `compile_hir_to_bitcode`).
        if self.effective_target().is_linux() {
            crate::post_link::apply_section_partitioning(&module);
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
    /// `TargetMachine` re-scrapes LLVM's subtarget info (not free), and
    /// this path runs on every `-O0` compile plus every stdlib-merged
    /// build — the parallel `axle_cli` integration-test harness alone
    /// drives many such calls per process. `TargetMachine` is
    /// `!Send + !Sync + !Clone`, so the cache cannot be a process-wide
    /// `static` (and `unsafe impl Send` would be UB the moment two
    /// threads touch the same machine); a `thread_local!` of `Rc`s keeps
    /// the reuse within one thread, where sharing is always sound.
    fn generic_target_machine(&self) -> Result<Rc<TargetMachine>, Vec<CodegenError>> {
        let key = axle_codegen_kernel::MachineKey {
            triple: self.effective_target().triple().to_string(),
            // Generic by design: this machine drives target-independent
            // passes, so it must not inherit the host's tuning.
            cpu: String::new(),
            features: String::new(),
            opt: self.opt_level.to_inkwell(),
            reloc: self.reloc_mode(),
            code_model: axle_codegen_kernel::DEFAULT_CODE_MODEL,
        };
        GENERIC_MACHINE_CACHE
            .with(|cache| {
                cache.borrow_mut().get_or_try_build(key, |k| {
                    crate::ensure_targets_for_triple(&k.triple);
                    axle_codegen_kernel::build_machine_for_key(k)
                })
            })
            .map_err(|e| codegen_err_vec(pass_manager_machine_error(e)))
    }

    /// Run `globaldce` alone against a generic target machine, to drop
    /// unreferenced `Internal` definitions when the full optimisation
    /// pipeline (which would otherwise do it) is not run. Kept minimal:
    /// the only goal is to stop dead stdlib bodies reaching object emit.
    fn strip_dead_globals(&self, module: &Module<'_>) -> Result<(), Vec<CodegenError>> {
        let machine = self.generic_target_machine()?;
        module
            .run_passes(
                "globaldce",
                &machine,
                inkwell::passes::PassBuilderOptions::create(),
            )
            .map_err(|e| codegen_err_vec(crate::error::msg::pass_manager_pipeline_failed(e)))
    }

    /// Fold every `native_ir` blob into `module` as `available_externally`,
    /// so LLVM **inlines** these native hot leaves (`axle_shared_free`, …) at
    /// the call site instead of calling across the opaque `libaxle_runtime.a`
    /// boundary. The real definitions stay in the staticlib, so
    /// `available_externally` emits no competing symbol and any non-inlined
    /// call still resolves.
    ///
    /// Gated to `-O ≥ 1` on a **host** target: only `-O ≥ 1` runs the inliner
    /// (`run_passes` later), and the IR carries the host datalayout/triple
    /// (`build.rs` builds it for the host `TARGET`), so a cross-target user
    /// module would mismatch. A cross or `-O0` build keeps the calls
    /// out-of-line — a perf difference, never a correctness one.
    ///
    /// Each imported definition is set to `available_externally` and has its
    /// rustc-baked `target-cpu` / `target-features` string attributes
    /// stripped: an empty feature set is a subset of every caller's, so the
    /// leaf inlines regardless of the user function's host-CPU tuning (LLVM
    /// refuses to inline a callee whose target-features the caller lacks).
    fn import_native_ir<'ctx>(
        &self,
        module: &Module<'ctx>,
        context: &'ctx Context,
    ) -> Result<(), Vec<CodegenError>> {
        // The mechanism — parse → re-tag `available_externally` (target
        // attrs stripped) → `link_in_module`, one leaf at a time — is
        // Axle-agnostic LLVM plumbing owned by the kernel's
        // `NativeIrRegistry`. The gate below is the Axle decision (only
        // `-O ≥ 1` runs the inliner; the IR carries the host layout/triple)
        // and stays here.
        if !self.opt_level.enables_passes() || self.effective_target() != crate::TargetSpec::host()
        {
            return Ok(());
        }
        if !self.native_ir.is_empty() {
            self.native_ir
                .fold_into(module, context)
                .map_err(|e| codegen_err_vec(module_link_error(e.leaf_name, e.source)))?;
        }
        // Out-of-line leaves (`linkonce_odr`): a real in-module symbol LICM can
        // hoist the call to, never inlined into the caller (see `linkonce_ir`).
        if !self.linkonce_ir.is_empty() {
            self.linkonce_ir
                .fold_into_linkonce(module, context)
                .map_err(|e| codegen_err_vec(module_link_error(e.leaf_name, e.source)))?;
        }
        Ok(())
    }

    /// Fold every `extra_bitcodes` blob into `module` so passes see
    /// stdlib / runtime bodies (cross-module inlining, IPO) and lld
    /// finds every Axle-defined non-extern "C" fn at link time.
    fn link_extra_bitcodes<'ctx>(
        &self,
        module: &Module<'ctx>,
        context: &'ctx Context,
    ) -> Result<(), Vec<CodegenError>> {
        for (idx, bc) in self.extra_bitcodes.iter().enumerate() {
            let name = format!("extra-bitcode-{}", idx);
            axle_codegen_kernel::link_bitcode_module(module, context, bc, &name)
                .map_err(|e| codegen_err_vec(module_link_error(&name, e)))?;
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
        let (cpu, features) = self.effective_cpu_attrs();
        axle_codegen_kernel::build_machine(
            &triple,
            cpu.as_deref().unwrap_or(""),
            features.as_deref().unwrap_or(""),
            self.opt_level.to_inkwell(),
            self.reloc_mode(),
            axle_codegen_kernel::DEFAULT_CODE_MODEL,
        )
        .map(Some)
        .map_err(|e| codegen_err_vec(pass_manager_machine_error(e)))
    }

    /// Run the pass pipeline for the current level.
    ///
    /// `Some(machine)` is the host-tuned machine from
    /// `pass_target_machine` (`-O ≥ 1`) — the full `default<O…>`
    /// pipeline. `None` is `-O0`: rather than skip passes entirely, run
    /// the neutral canonicalization spec (`mem2reg,sroa,instcombine,
    /// simplifycfg`) against a *generic* machine so the binding
    /// alloca/store traffic is promoted even in a default build. Both
    /// funnel through `run_pipeline`, which reads the level's spec.
    pub(crate) fn run_passes(
        &self,
        module: &Module<'_>,
        machine: Option<&TargetMachine>,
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
        machine: &TargetMachine,
    ) -> Result<(), Vec<CodegenError>> {
        let opts = inkwell::passes::PassBuilderOptions::create();
        if self.opt_level.wants_merge_functions() {
            opts.set_merge_functions(true);
        }
        module
            .run_passes(self.opt_level.pass_pipeline_spec(), machine, opts)
            .map_err(|e| codegen_err_vec(crate::error::msg::pass_manager_pipeline_failed(e)))
    }

    /// CPU + feature attribute pair to stamp on the module / target
    /// machine. Returns the host CPU + features only when optimising
    /// (`-O ≥ 1`) AND the effective target is the host; otherwise
    /// `(None, None)` for a generic CPU.
    ///
    /// The host CPU name + feature string (e.g. `+avx512f`) describe
    /// the machine running the compiler. Stamping them on a
    /// cross-compile target (`--target aarch64-…` from an x86-64 host,
    /// or vice versa) tells the backend to emit instructions the
    /// *target* CPU may not implement — a `SIGILL` at runtime on the
    /// target, with no diagnostic. The tuning is therefore gated on
    /// `effective_target() == TargetSpec::host()`; a cross target
    /// falls back to the generic CPU, matching the `TargetCpu::Generic`
    /// object-emit path.
    fn host_tuned_cpu_attrs(&self) -> (Option<String>, Option<String>) {
        if self.opt_level.enables_passes() && self.effective_target() == crate::TargetSpec::host() {
            host_cpu_attrs()
        } else {
            (None, None)
        }
    }

    /// CPU + feature attribute pair the emit paths actually use, in
    /// priority order: an explicit `--target-cpu` /
    /// `--target-features` (either axis) wins unconditionally;
    /// otherwise the host-tuned default (host CPU at `-O ≥ 1` on a host
    /// target, else generic). Keeping the no-flag branch on
    /// `host_tuned_cpu_attrs` preserves the cross-compile-safety and
    /// bitcode-reproducibility guarantees (a cross target with no flag
    /// stays generic).
    fn effective_cpu_attrs(&self) -> (Option<String>, Option<String>) {
        if self.target_cpu.is_none() && self.target_features.is_none() {
            return self.host_tuned_cpu_attrs();
        }
        (self.target_cpu.clone(), self.target_features.clone())
    }
}

/// Map a kernel [`ModuleLinkError`](axle_codegen_kernel::ModuleLinkError)
/// onto the linker diagnostic factories, preserving both the
/// parse-vs-link distinction and the blob's `name` (the kernel carries
/// the LLVM detail but not the back-end's message wording — CONV-008).
pub(crate) fn module_link_error(name: &str, e: axle_codegen_kernel::ModuleLinkError) -> String {
    match e {
        axle_codegen_kernel::ModuleLinkError::Parse(detail) => {
            crate::error::msg::failed_to_parse_bitcode(name, detail)
        }
        axle_codegen_kernel::ModuleLinkError::Link(detail) => {
            crate::error::msg::llvm_link_of_failed(name, detail)
        }
    }
}

/// Map a kernel [`TargetMachineError`](axle_codegen_kernel::TargetMachineError)
/// onto the pass-manager diagnostic factories: an unresolved triple and
/// an unavailable machine surface as distinct user-facing messages.
fn pass_manager_machine_error(e: axle_codegen_kernel::TargetMachineError) -> String {
    match e {
        axle_codegen_kernel::TargetMachineError::UnknownTriple(detail) => {
            crate::error::msg::pass_manager_target_resolution_failed(detail)
        }
        axle_codegen_kernel::TargetMachineError::MachineUnavailable => {
            crate::error::msg::pass_manager_target_machine_failed().to_string()
        }
    }
}

/// Run `module.verify()` and map a failure to a typed
/// [`CodegenError`]. Used by `compile_hir_to_bitcode` (the bitcode
/// folded into other modules must be structurally valid before it
/// leaves codegen) and by `prepare_user_module`, so every user-facing
/// emit path (binary / ir / object / asm) is verified too.
pub(super) fn verify_module(module: &Module<'_>) -> Result<(), Vec<CodegenError>> {
    module.verify().map_err(|errors| {
        codegen_err_vec(crate::error::msg::module_verify_failed(errors.to_string()))
    })
}

thread_local! {
    /// Per-thread memo of the generic target machines
    /// [`Compiler::generic_target_machine`] has already built. The reuse
    /// mechanism (linear-scan `Vec`, `Rc` sharing, cache-or-build) lives
    /// in the kernel's [`MachineCache`](axle_codegen_kernel::MachineCache);
    /// a `thread_local!` keeps it per thread because `TargetMachine` is
    /// `!Send + !Sync`, so a process-wide `static` would be unsound.
    static GENERIC_MACHINE_CACHE: RefCell<axle_codegen_kernel::MachineCache> =
        const { RefCell::new(axle_codegen_kernel::MachineCache::new()) };
}

/// Host CPU + feature attribute pair, cached for the process lifetime.
/// Consulted by `host_tuned_cpu_attrs` for both the per-fn attrs
/// (`compile_module`) and the machine ctor (`pass_target_machine`); the
/// LLVM scrape isn't free, so amortising the callers behind one cache
/// matters in long-running consumers (LSP, test harnesses driving many
/// compiles).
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

#[cfg(test)]
mod tests {
    use super::verify_module;
    use super::Compiler;
    use inkwell::context::Context;
    use std::rc::Rc;

    /// A second call with the same `(triple, opt, reloc)` key must hit
    /// the thread-local cache — the very allocation the first call
    /// built, not a freshly-scraped `TargetMachine` — proving the cache
    /// actually short-circuits the expensive LLVM subtarget lookup
    /// rather than merely compiling.
    #[test]
    fn test_generic_target_machine_reuses_the_cached_allocation() {
        let compiler =
            Compiler::new("generic_machine_cache_test").with_target(crate::TargetSpec::host());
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
        let ctx = Context::create();
        let module = ctx.create_module("verify_ok");
        let fn_ty = ctx.void_type().fn_type(&[], false);
        let f = module.add_function("f", fn_ty, None);
        let builder = ctx.create_builder();
        let entry = ctx.append_basic_block(f, "entry");
        builder.position_at_end(entry);
        builder.build_return(None).expect("ret must build");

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
        let ctx = Context::create();
        let module = ctx.create_module("verify_bad");
        let fn_ty = ctx.void_type().fn_type(&[], false);
        let f = module.add_function("f", fn_ty, None);
        let _entry = ctx.append_basic_block(f, "entry");

        assert!(
            verify_module(&module).is_err(),
            "a block with no terminator must fail the verification gate"
        );
    }
}
