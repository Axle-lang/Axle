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
//!
//! This module owns the builder struct + configuration surface; the
//! lowering / pass machinery lives in [`pipeline`], the entry points
//! in [`emit`]. Bitcode linking + multi-bitcode merge live in
//! `super::linker`.

mod alloc_stats;
mod codegen_options;
mod emit;
mod fold;
mod parallel;
mod pipeline;

pub(crate) use pipeline::module_link_error;

use axle_hir::stdlib_metadata::StdlibMetadata;

use axle_codegen_kernel::machine;
use axle_codegen_kernel::machine::Reloc;
use axle_codegen_kernel::module::{NativeIrLeaf, NativeIrRegistry};

use crate::binary::LinkConfig;
use crate::config::OptLevel;
use crate::target::TargetSpec;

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
    /// Named textual-LLVM-IR leaves of **native** (Rust) hot bodies whose
    /// symbols are **also** defined in the linked staticlibs (e.g.
    /// `axle_runtime::RUNTIME_NATIVE_IR`). Unlike `extra_bitcodes` (Axle-defined
    /// bodies merged verbatim), each leaf is imported as `available_externally`
    /// (target-features stripped) so LLVM inlines it at the call site while
    /// the real definition stays in the `.a` — no competing symbol is
    /// emitted. Folded in only at `-O ≥ 2` on a host target (the IR carries
    /// the host datalayout). An empty leaf (registered by
    /// `with_native_ir_leaves`) keeps its call out-of-line. Bookkeeping — the
    /// fold mechanism itself — lives in `axle_codegen_kernel::module::NativeIrRegistry`.
    native_ir: NativeIrRegistry,
    /// Native (Rust) leaves that must be folded **out-of-line** as
    /// `linkonce_odr` rather than `available_externally` (e.g.
    /// `axle_runtime::RUNTIME_LINKONCE_IR`'s `axle_sdiv_magic`). Their whole
    /// value is a single LICM-hoistable call, so `available_externally`
    /// (which needs the call to *inline*) is wrong: the body carries a bounded
    /// loop that must stay out of the caller's hot loop. `linkonce_odr` emits
    /// the definition in-module — satisfying the reference so the monolithic
    /// `libaxle_runtime.a` object is never pulled — and `globaldce` drops it
    /// when unused. Folded at the same `-O ≥ 2` host gate as `native_ir`.
    linkonce_ir: NativeIrRegistry,
    /// External libraries (and their search directories) to link
    /// beyond the runtime/system set — filled from the CLI
    /// `--link-lib` / `--lib-path` flags and the project manifest's
    /// `[link]` table. Empty by default. See [`binary::LinkConfig`].
    link_libs: Vec<String>,
    lib_paths: Vec<String>,
    /// Explicit relocation-model override from [`Compiler::with_reloc_mode`].
    /// `None` (the default) hands the choice to the intent-driven policy
    /// in [`Compiler::reloc_mode`]; `Some(_)` pins the model and always
    /// wins over that policy (the `--pie` escape hatch rides this). Read
    /// only through [`Compiler::reloc_mode`] so one decision governs the
    /// pass, generic, and object-emit machines.
    reloc_override: Option<Reloc>,
    /// Intent bit: this compile produces a final, self-linked executable
    /// (as opposed to a relocatable object / bitcode blob the user links
    /// later). Routed — not a shape read off the HIR — so the linked-exe
    /// policy (a static-reloc, non-PIE ELF) is a decision the driver
    /// stamps once and [`Compiler::reloc_mode`] transcribes. Off by
    /// default; the emit paths that produce a relocatable artefact leave
    /// it off so they stay PIC.
    final_exe: bool,
    /// Explicit `"target-cpu"` override from `--target-cpu`. When
    /// `Some`, it names the CPU axis and wins over the default at every emit
    /// path (stamped as a per-fn attribute and handed to the pass machine).
    /// `None` keeps the default — the effective target's portable baseline, or
    /// the host CPU under [`Compiler::with_native_tuning`].
    target_cpu: Option<String>,
    /// Explicit `"target-features"` override from `--target-features`,
    /// paired with [`Compiler::target_cpu`].
    target_features: Option<String>,
    /// Intent bit: this build asked, explicitly, to tune for the machine it is
    /// running on (`--target-cpu native`). Off by default, so an ordinary build
    /// gets the effective target's portable baseline
    /// ([`axle_codegen_kernel::machine::baseline_cpu`]) rather than the host
    /// CPU. Read through [`Compiler::host_tuning`]; a cross-compile target
    /// still refuses it, because the host's features are not the target's.
    native_tuning: bool,
    /// Intent bit: this build counts its allocations. Redirects the linked
    /// module's allocator declarations onto the runtime's counting stand-ins
    /// (see `alloc_stats`), which then
    /// report at exit. Off by default, and off is byte-identical to a build
    /// that has never heard of the flag — the redirect is the whole mechanism,
    /// so there is nothing to pay for when it does not run.
    alloc_stats: bool,
    /// Intent bit: this build carries the profiler's entry / exit hooks, and
    /// its allocations are charged to the call path that made them.
    ///
    /// Implies the allocator redirect: the memory half of a profile is read
    /// through the same counting shims `alloc_stats` installs, so asking for
    /// one asks for the other. Off by default, and off leaves the emitted IR
    /// byte-identical — the hooks are the whole mechanism.
    profile: bool,
    /// How many object files the binary path emits, when the caller pinned a
    /// number. `None` — the default — lets [`Compiler::unit_plans`] size the
    /// split from the program's own weight and the machine's parallelism, and
    /// a small program stays at one unit either way.
    ///
    /// `Some(1)` is not merely "one unit": it is the pre-split path, the same
    /// single module and the same code every non-binary emit takes.
    codegen_units: Option<usize>,
}

impl Compiler {
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
            target: None,
            stdlib_meta: None,
            // The enum's own default rather than a second opinion. Below `-O2`
            // the levels are indistinguishable to codegen — same pipeline spec,
            // machine tier and IR passes — so name the ladder's default.
            opt_level: OptLevel::default(),
            internal_linkage_default: false,
            extra_bitcodes: Vec::new(),
            native_ir: NativeIrRegistry::new(),
            linkonce_ir: NativeIrRegistry::new(),
            link_libs: Vec::new(),
            lib_paths: Vec::new(),
            reloc_override: None,
            final_exe: false,
            target_cpu: None,
            target_features: None,
            native_tuning: false,
            alloc_stats: false,
            profile: false,
            codegen_units: None,
        }
    }

    /// Count this build's allocations and report them at exit.
    ///
    /// A diagnostic build: the shims add a call and two atomics per allocation,
    /// so its *counts* are exact and its *duration* is not the program's. Time
    /// is measured with this off.
    pub fn with_alloc_stats(mut self, on: bool) -> Self {
        self.alloc_stats = on;
        self
    }

    /// Whether the allocator redirect runs on the linked module.
    ///
    /// True for a profiling build too: the memory half of a profile is read
    /// through the same shims, so the two intents share one mechanism rather
    /// than installing a second set of stand-ins beside the first.
    pub(crate) fn alloc_stats(&self) -> bool {
        self.alloc_stats || self.profile
    }

    /// Emit the profiler's entry / exit hooks into every function this build
    /// lowers, and charge its allocations to the call path.
    ///
    /// A diagnostic build, and a heavier one than `--alloc-stats`: two clock
    /// reads and a lock per call. What it buys is the one thing a sampler
    /// cannot get here — a name for every frame, including the ones the
    /// optimiser inlined, because the hooks are emitted before it runs.
    pub fn with_profile(mut self, on: bool) -> Self {
        self.profile = on;
        self
    }

    /// Whether the profiler's hooks are emitted.
    pub(crate) fn profile(&self) -> bool {
        self.profile
    }

    /// Pin the number of codegen units the binary path emits.
    ///
    /// `Some(1)` forces the single-module build; `None` restores the size- and
    /// parallelism-derived default. Only the binary path splits — every other
    /// emit (`llvm`, `asm`, `object`, `bitcode`) is one module by definition,
    /// because its artefact is one file.
    pub fn with_codegen_units(mut self, units: Option<usize>) -> Self {
        self.codegen_units = units;
        self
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
    fn link_config(&self) -> LinkConfig {
        LinkConfig {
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

    /// Register a batch of named native hot leaves (e.g.
    /// `axle_runtime::RUNTIME_NATIVE_IR`, a `&[(&str, &[u8])]` pairing each
    /// leaf's name with its textual LLVM IR) for `available_externally`
    /// import, so LLVM inlines each one into the caller instead of crossing
    /// the staticlib boundary. Their real definitions stay in the `.a`. An
    /// empty blob (rustc unavailable at the source crate's build) is a
    /// documented no-op per entry — that leaf's calls stay out-of-line, a
    /// perf difference only. Each `name` surfaces only in LLVM's own
    /// diagnostics and a fold-failure message (CONV-008 stays here, not in
    /// the kernel). The merge is gated to `-O ≥ 2` on a host target in
    /// `prepare_user_module`.
    pub fn with_native_ir_leaves(mut self, leaves: &[(&'static str, &'static [u8])]) -> Self {
        for (name, ir) in leaves {
            self.native_ir.register(NativeIrLeaf::new(name, ir));
        }
        self
    }

    /// Register native-IR leaves folded **out-of-line** as `linkonce_odr`
    /// (e.g. `axle_runtime::RUNTIME_LINKONCE_IR`). Unlike
    /// [`Self::with_native_ir_leaves`], these keep their call — LLVM's LICM
    /// hoists it; the body (paired with `#[inline(never)]` in its source) is
    /// never inlined into the caller's loop. Same `-O ≥ 2` host gate and same
    /// empty-blob-is-a-no-op contract. See the `linkonce_ir` field doc.
    pub fn with_linkonce_ir_leaves(mut self, leaves: &[(&'static str, &'static [u8])]) -> Self {
        for (name, ir) in leaves {
            self.linkonce_ir.register(NativeIrLeaf::new(name, ir));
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

    /// Set the IR optimization level. The default is `O1`: every HIR
    /// transform, and the canonicalisation set rather than an LLVM pipeline.
    /// `O2` is the first level that runs `default<O…>`.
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

    /// Pin the relocation model explicitly, overriding the intent-driven
    /// policy. Pass [`Reloc::Static`] for a fully static build, or
    /// [`Reloc::Pic`] to force position-independence back on (the
    /// `--pie` escape hatch on a hardened distro). An explicit override
    /// always wins over [`Compiler::with_final_exe`]; governs every
    /// `Machine` the compiler constructs.
    pub fn with_reloc_mode(mut self, reloc: Reloc) -> Self {
        self.reloc_override = Some(reloc);
        self
    }

    /// Declare that this compile produces a final, self-linked
    /// executable. When set (and no explicit [`Compiler::with_reloc_mode`]
    /// override is present), an ELF/Linux target switches to
    /// [`Reloc::Static`] so the linker can emit a non-PIE binary
    /// (`-no-pie`), trading ASLR for smaller/faster relocations. macOS,
    /// Windows, and every relocatable-artefact path leave it off and stay
    /// PIC. Off by default.
    pub fn with_final_exe(mut self, on: bool) -> Self {
        self.final_exe = on;
        self
    }

    /// Set the explicit `"target-cpu"` / `"target-features"` overrides —
    /// the `--target-cpu` / `--target-features` passthrough. Each axis
    /// is independent: an explicit `--target-cpu` wins the CPU axis
    /// outright, and an explicit `--target-features` wins the feature
    /// axis, each falling back to the build's default
    /// ([`Compiler::with_native_tuning`]) on the axis it does not name.
    /// Both `None` (the default) leaves the whole pair to that default.
    pub fn with_target_cpu_attrs(mut self, cpu: Option<String>, features: Option<String>) -> Self {
        self.target_cpu = cpu;
        self.target_features = features;
        self
    }

    /// Tune this build for the machine the compiler is running on — the
    /// `--target-cpu native` request, resolved by the CLI.
    ///
    /// Off by default: an ordinary build gets the effective target's portable
    /// baseline ([`axle_codegen_kernel::machine::baseline_cpu`]) at every
    /// optimisation level, so a binary built at `-O2` on one machine still runs
    /// on another. On, [`Compiler::effective_cpu_attrs`] answers the host CPU +
    /// feature pair on a host target, and the baseline on a cross-compile
    /// target where the host's features do not apply.
    pub fn with_native_tuning(mut self, on: bool) -> Self {
        self.native_tuning = on;
        self
    }

    /// Effective target — `with_target` override, host fallback.
    fn effective_target(&self) -> TargetSpec {
        self.target.clone().unwrap_or_else(TargetSpec::host)
    }

    /// Relocation model for every machine this compiler builds — the
    /// single decision point the pass / generic / object-emit machines
    /// all read. Precedence: an explicit [`Compiler::with_reloc_mode`]
    /// override always wins; otherwise a final ELF/Linux executable
    /// ([`Compiler::with_final_exe`]) is `Static` (non-PIE), and every
    /// other case keeps the position-independent default
    /// ([`axle_codegen_kernel::machine::DEFAULT_RELOC`], `PIC`).
    pub(crate) fn reloc_mode(&self) -> Reloc {
        if let Some(reloc) = self.reloc_override {
            return reloc;
        }
        if self.final_exe && self.effective_target().is_linux() {
            return Reloc::Static;
        }
        machine::DEFAULT_RELOC
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::{Arch, Platform};

    fn compiler_for(platform: Platform) -> Compiler {
        Compiler::new("reloc_test").with_target(TargetSpec::new(platform, Arch::X86_64))
    }

    /// A final ELF/Linux executable drops to `Static` so the linker can
    /// emit a non-PIE binary (`-no-pie`).
    #[test]
    fn test_reloc_mode_final_exe_linux_is_static() {
        let compiler = compiler_for(Platform::Linux).with_final_exe(true);
        assert_eq!(compiler.reloc_mode(), Reloc::Static);
    }

    /// A relocatable artefact (no `final_exe`) keeps the PIC default even
    /// on Linux — objects the user links later must stay position-independent.
    #[test]
    fn test_reloc_mode_linux_without_final_exe_is_pic() {
        let compiler = compiler_for(Platform::Linux);
        assert_eq!(compiler.reloc_mode(), machine::DEFAULT_RELOC);
    }

    /// macOS never takes the static path — a final exe there stays PIC
    /// (`-no-pie` is a GNU-ld spelling ld64 rejects).
    #[test]
    fn test_reloc_mode_final_exe_macos_stays_pic() {
        let compiler = compiler_for(Platform::MacOs).with_final_exe(true);
        assert_eq!(compiler.reloc_mode(), machine::DEFAULT_RELOC);
    }

    /// Windows (COFF) is untouched by the ELF static policy.
    #[test]
    fn test_reloc_mode_final_exe_windows_stays_pic() {
        let compiler = compiler_for(Platform::Windows).with_final_exe(true);
        assert_eq!(compiler.reloc_mode(), machine::DEFAULT_RELOC);
    }

    /// The explicit `--pie` override (`with_reloc_mode(PIC)`) wins even on
    /// a final ELF/Linux executable that would otherwise go `Static`.
    #[test]
    fn test_reloc_mode_pic_override_wins_over_final_exe_linux() {
        let compiler = compiler_for(Platform::Linux)
            .with_final_exe(true)
            .with_reloc_mode(Reloc::Pic);
        assert_eq!(compiler.reloc_mode(), Reloc::Pic);
    }

    /// An explicit `Static` override applies even without the `final_exe`
    /// intent — the override is unconditional.
    #[test]
    fn test_reloc_mode_static_override_wins_without_final_exe() {
        let compiler = compiler_for(Platform::Linux).with_reloc_mode(Reloc::Static);
        assert_eq!(compiler.reloc_mode(), Reloc::Static);
    }
}
