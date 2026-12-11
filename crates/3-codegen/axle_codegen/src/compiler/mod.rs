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
//! This module owns the builder struct and its configuration surface; the
//! lowering and pass machinery lives in [`pipeline`], the file-writing entry
//! points in [`emit`], and the two bitcode entry points in
//! [`crate::bitcode_link`].

mod alloc_stats;
mod codegen_options;
mod emit;
mod fold;
mod intent;
mod machine_level;
mod parallel;
mod pipeline;
mod unit_planning;
mod vector_kernels;

pub use intent::{
    AllocStats, DefaultLinkage, FinalArtifact, NativeLeaves, NativeTuning, Profiling,
};
pub(crate) use pipeline::module_link_error;

use axle_codegen_lower::OptLevel;
use axle_common::target::Target;
use axle_hir::stdlib_metadata::StdlibMetadata;

use axle_codegen_llvm_kernel::machine;
use axle_codegen_llvm_kernel::machine::Reloc;
use axle_codegen_llvm_kernel::module::{NativeIrLeaf, NativeIrRegistry};

use axle_link::LinkConfig;

/// Configuration for a single codegen run.
#[derive(Debug, Clone)]
pub struct Compiler {
    pub(crate) module_name: String,
    target: Option<Target>,
    /// The bindings of the compiler-internal roles, resolved once per build:
    /// [`StdlibMetadata::with_defaults`] until [`Self::with_stdlib`] replaces them.
    stdlib_meta: StdlibMetadata,
    opt_level: OptLevel,
    /// Must stay `External` for the stdlib bitcode build: linking the bitcode
    /// into the user module renames Internal symbols, which breaks the user
    /// side's post-link resolution against stdlib bodies.
    internal_linkage_default: DefaultLinkage,
    /// Bitcode blobs folded into the user module before emit (the CLI injects
    /// `axle_stdlib::STDLIB_BITCODE` and `axle_runtime::RUNTIME_BITCODE`), so
    /// Axle-defined stdlib and runtime functions resolve at link time. Empty
    /// for the stdlib's own build.
    extra_bitcodes: Vec<&'static [u8]>,
    /// Textual-IR leaves of **native** (Rust) hot bodies also defined in the
    /// linked staticlibs (`axle_runtime::RUNTIME_NATIVE_IR`). Unlike
    /// `extra_bitcodes` (Axle bodies merged verbatim), each leaf is imported
    /// `available_externally` with target-features stripped, so LLVM inlines
    /// it while the real definition stays in the `.a` and no competing symbol
    /// is emitted.
    ///
    /// Folded only at `-O ≥ 2` on a host target (the IR carries the
    /// host datalayout); an empty leaf keeps its call out-of-line. The fold
    /// mechanism is [`axle_codegen_llvm_kernel::module::NativeIrRegistry`].
    native_ir: NativeIrRegistry,
    /// Native leaves folded **out-of-line** as `linkonce_odr`
    /// (`axle_runtime::RUNTIME_LINKONCE_IR`'s `axle_sdiv_magic`). Their value
    /// is one LICM-hoistable call, and the body carries a bounded loop that
    /// must stay out of the caller's hot loop, so `available_externally`
    /// (which needs the call to inline) is wrong.
    ///
    /// The in-module definition satisfies the reference, so the monolithic
    /// `libaxle_runtime.a` object is never pulled, and `globaldce` drops it
    /// when unused. Same `-O ≥ 2` host gate as `native_ir`.
    linkonce_ir: NativeIrRegistry,
    /// The leaves holding the runtime's vector math kernels
    /// (`axle_runtime::RUNTIME_VECTOR_KERNEL_IR`). Folded only into a module
    /// that names a kernel, and inlined after the level's pipeline; see
    /// `vector_kernels.rs`. Same `-O ≥ 2` host gate as `native_ir`.
    vector_kernel_ir: NativeIrRegistry,
    /// External libraries and search directories linked beyond the
    /// runtime/system set: the CLI `--link-lib` / `--lib-path` flags and the
    /// manifest's `[link]` table. See [`LinkConfig`].
    link_libs: Vec<String>,
    lib_paths: Vec<String>,
    /// Override from [`Compiler::with_reloc_mode`]; always wins over the
    /// intent-driven policy (the `--pie` escape hatch rides it). Read only
    /// through [`Compiler::reloc_mode`] so one decision governs the pass,
    /// generic and object-emit machines.
    reloc_override: Option<Reloc>,
    /// Whether this compile produces a self-linked executable rather than a
    /// relocatable artefact. The driver states it once and
    /// [`Compiler::reloc_mode`] transcribes the linked-exe policy (static
    /// reloc, non-PIE ELF); relocatable emit paths leave it `Object` so they
    /// stay PIC.
    final_exe: FinalArtifact,
    /// `--target-cpu`: names the CPU axis and wins over the default at every
    /// emit path (per-fn attribute and pass machine). `None` keeps the
    /// effective target's portable baseline, or the host CPU under
    /// [`Compiler::with_native_tuning`].
    target_cpu: Option<String>,
    /// `--target-features`: the feature axis paired with `target_cpu`.
    target_features: Option<String>,
    /// `--target-cpu native`. Portable by default, so an ordinary build gets
    /// the target's baseline ([`axle_codegen_llvm_kernel::machine::baseline_cpu`])
    /// rather than the host CPU. Read through
    /// [`host_tuning`](Compiler::host_tuning), which refuses it for a
    /// cross-compile target: the host's features are not the target's.
    native_tuning: NativeTuning,
    /// Redirects the linked module's allocator declarations onto the runtime's
    /// counting stand-ins (see [`alloc_stats`]), which report at exit. Off is
    /// byte-identical to a build without the feature: the redirect is the whole
    /// mechanism.
    alloc_stats: AllocStats,
    /// Whether the runtime's native leaves are folded into an optimised host
    /// build (see [`fold`]).
    native_leaves: NativeLeaves,
    /// Carries the profiler's entry / exit hooks and charges allocations to
    /// the call path that made them.
    ///
    /// Implies the allocator redirect: the memory half of a profile is read
    /// through the counting shims `alloc_stats` installs. Off leaves the
    /// emitted IR byte-identical.
    profile: Profiling,
    /// Object files the binary path emits, when the caller pinned a number.
    /// `None` sizes the split from the program's weight and the machine's
    /// parallelism; a small program stays at one unit either way.
    ///
    /// `Some(1)` is the single-module path, the same code every non-binary
    /// emit takes.
    codegen_units: Option<usize>,
}

impl Compiler {
    /// A compiler for the module `module_name`, every intent at its default:
    /// host target, portable CPU, external linkage, no extra bitcode, no
    /// allocation counting, no profiling.
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
            target: None,
            stdlib_meta: StdlibMetadata::with_defaults(),
            // The enum's own default, not a second opinion held here.
            opt_level: OptLevel::default(),
            internal_linkage_default: DefaultLinkage::External,
            extra_bitcodes: Vec::new(),
            native_ir: NativeIrRegistry::new(),
            linkonce_ir: NativeIrRegistry::new(),
            vector_kernel_ir: NativeIrRegistry::new(),
            link_libs: Vec::new(),
            lib_paths: Vec::new(),
            reloc_override: None,
            final_exe: FinalArtifact::Object,
            target_cpu: None,
            target_features: None,
            native_tuning: NativeTuning::Portable,
            alloc_stats: AllocStats::Off,
            native_leaves: NativeLeaves::Folded,
            profile: Profiling::Off,
            codegen_units: None,
        }
    }

    /// Count this build's allocations and report them at exit.
    ///
    /// A diagnostic build: the shims add a call and atomics per allocation, so
    /// its counts are exact and its duration is not the program's.
    pub fn with_alloc_stats(mut self, stats: AllocStats) -> Self {
        self.alloc_stats = stats;
        self
    }

    /// Fold the runtime's native leaves into an optimised host build, or keep
    /// them as calls.
    pub fn with_native_leaves(mut self, leaves: NativeLeaves) -> Self {
        self.native_leaves = leaves;
        self
    }

    /// Whether the allocator redirect runs on the linked module: true for a
    /// profiling build too, which shares the one set of stand-ins.
    pub(crate) fn alloc_stats(&self) -> bool {
        self.alloc_stats.is_on() || self.profile.is_on()
    }

    /// Emit the profiler's entry / exit hooks into every function this build
    /// lowers, and charge its allocations to the call path.
    ///
    /// A heavier diagnostic build than `--alloc-stats`: clock reads and a lock
    /// per call. It names every frame, including the ones the optimiser
    /// inlines, because the hooks are emitted before it runs.
    pub fn with_profile(mut self, profile: Profiling) -> Self {
        self.profile = profile;
        self
    }

    /// Whether the profiler's hooks are emitted.
    pub(crate) fn profile(&self) -> bool {
        self.profile.is_on()
    }

    /// Pin the number of codegen units the binary path emits.
    ///
    /// `Some(1)` forces the single-module build; `None` restores the size- and
    /// parallelism-derived default. Only the binary path splits: every other
    /// emit (`llvm`, `asm`, `object`, `bitcode`) produces one file.
    pub fn with_codegen_units(mut self, units: Option<usize>) -> Self {
        self.codegen_units = units;
        self
    }

    /// Link an external library (e.g. `SDL2`), spelled per platform
    /// (`/DEFAULTLIB:` / `-l`).
    pub fn with_link_lib(mut self, lib: impl Into<String>) -> Self {
        self.link_libs.push(lib.into());
        self
    }

    /// Search `dir` for external libraries (`/LIBPATH:` / `-L`).
    pub fn with_lib_path(mut self, dir: impl Into<String>) -> Self {
        self.lib_paths.push(dir.into());
        self
    }

    /// The libraries and search paths gathered by
    /// [`with_link_lib`](Self::with_link_lib) and
    /// [`with_lib_path`](Self::with_lib_path).
    fn link_config(&self) -> LinkConfig {
        LinkConfig {
            libs: self.link_libs.clone(),
            paths: self.lib_paths.clone(),
        }
    }

    /// Fold a bitcode blob into the user module before the object is emitted,
    /// so Axle-defined stdlib and runtime bodies are visible to lld. The
    /// production form of [`link_with_stdlib`](Self::link_with_stdlib)'s
    /// test-only single-blob path. An empty blob is ignored.
    pub fn with_extra_bitcode(mut self, bc: &'static [u8]) -> Self {
        if !bc.is_empty() {
            self.extra_bitcodes.push(bc);
        }
        self
    }

    /// Register native hot leaves (`axle_runtime::RUNTIME_NATIVE_IR`, each a
    /// name paired with its textual LLVM IR) for `available_externally` import,
    /// so LLVM inlines them instead of crossing the staticlib boundary. An
    /// empty blob (rustc unavailable when the source crate was built) is
    /// skipped: that leaf's calls stay out-of-line, a perf difference only. The
    /// fold is gated to `-O ≥ 2` on a host target (`fold_foreign_code`).
    pub fn with_native_ir_leaves(mut self, leaves: &[(&'static str, &'static [u8])]) -> Self {
        for (name, ir) in leaves {
            self.native_ir.register(NativeIrLeaf::new(name, ir));
        }
        self
    }

    /// Register native-IR leaves folded **out-of-line** as `linkonce_odr`
    /// (`axle_runtime::RUNTIME_LINKONCE_IR`). Unlike
    /// [`Self::with_native_ir_leaves`], the call is kept so LICM can hoist it,
    /// and the body (`#[inline(never)]` in its source) never lands in the
    /// caller's loop. Same `-O ≥ 2` host gate and empty-blob rule.
    pub fn with_linkonce_ir_leaves(mut self, leaves: &[(&'static str, &'static [u8])]) -> Self {
        for (name, ir) in leaves {
            self.linkonce_ir.register(NativeIrLeaf::new(name, ir));
        }
        self
    }

    /// Register the leaves holding the runtime's vector math kernels
    /// (`axle_runtime::RUNTIME_VECTOR_KERNEL_IR`). With none registered no call
    /// names a kernel and a widened math call stays one scalar call per lane.
    pub fn with_vector_kernel_leaves(mut self, leaves: &[(&'static str, &'static [u8])]) -> Self {
        for (name, ir) in leaves {
            self.vector_kernel_ir.register(NativeIrLeaf::new(name, ir));
        }
        self
    }

    /// Compile for `target` instead of the host.
    pub fn with_target(mut self, target: Target) -> Self {
        self.target = Some(target);
        self
    }

    /// Replace the [`StdlibMetadata`] codegen resolves the compiler-internal
    /// roles through, for a build whose stdlib binds one of them elsewhere than
    /// [`StdlibMetadata::with_defaults`] does.
    pub fn with_stdlib(mut self, meta: StdlibMetadata) -> Self {
        self.stdlib_meta = meta;
        self
    }

    /// Set the IR optimization level. The default is `O1`: the canonicalisation
    /// spec and the cost-model inliner. `O2` is the first level that runs
    /// `default<O…>`.
    pub fn with_opt_level(mut self, level: OptLevel) -> Self {
        self.opt_level = level;
        self
    }

    /// The configured optimisation level.
    pub fn opt_level(&self) -> OptLevel {
        self.opt_level
    }

    /// Make every emitted user fn internal except `main` and native
    /// declarations. The stdlib bitcode build leaves it `External` so
    /// the post-link resolution still binds user calls to stdlib bodies; the CLI
    /// sets it for end-user compiles.
    pub fn with_internal_linkage_default(mut self, linkage: DefaultLinkage) -> Self {
        self.internal_linkage_default = linkage;
        self
    }

    /// Pin the relocation model, overriding the [`Compiler::with_final_exe`]
    /// policy: [`Reloc::Static`] for a fully static build, [`Reloc::Pic`] to
    /// force position-independence back on (`--pie` on a hardened distro).
    /// Governs every `Machine` the compiler constructs.
    pub fn with_reloc_mode(mut self, reloc: Reloc) -> Self {
        self.reloc_override = Some(reloc);
        self
    }

    /// Declare that this compile produces a self-linked executable. Absent a
    /// [`Compiler::with_reloc_mode`] override, an ELF/Linux target then takes
    /// [`Reloc::Static`] so the linker can emit a non-PIE binary (`-no-pie`),
    /// trading ASLR for smaller relocations. macOS, Windows and every
    /// relocatable-artefact path stay PIC.
    pub fn with_final_exe(mut self, artifact: FinalArtifact) -> Self {
        self.final_exe = artifact;
        self
    }

    /// Set the `--target-cpu` / `--target-features` overrides. Each axis wins
    /// outright when named and falls back to the build's default
    /// ([`Compiler::with_native_tuning`]) when not.
    pub fn with_target_cpu_attrs(mut self, cpu: Option<String>, features: Option<String>) -> Self {
        self.target_cpu = cpu;
        self.target_features = features;
        self
    }

    /// Tune this build for the machine the compiler runs on (`--target-cpu
    /// native`, resolved by the CLI).
    ///
    /// Without it a build gets the target's portable baseline
    /// ([`axle_codegen_llvm_kernel::machine::baseline_cpu`]) at every optimisation
    /// level, so a binary built at `-O2` on one machine runs on another. With
    /// it, `effective_cpu_attrs` answers the host CPU and features on a host
    /// target and still the baseline on a cross-compile target.
    pub fn with_native_tuning(mut self, tuning: NativeTuning) -> Self {
        self.native_tuning = tuning;
        self
    }

    /// The [`with_target`](Self::with_target) target, else the host.
    fn effective_target(&self) -> Target {
        self.target.unwrap_or_else(Target::host)
    }

    /// Relocation model every machine this compiler builds reads. An explicit
    /// [`Compiler::with_reloc_mode`] wins; otherwise a final ELF/Linux
    /// executable ([`Compiler::with_final_exe`]) is `Static` (non-PIE), and
    /// everything else keeps [`axle_codegen_llvm_kernel::machine::DEFAULT_RELOC`]
    /// (`PIC`).
    pub(crate) fn reloc_mode(&self) -> Reloc {
        if let Some(reloc) = self.reloc_override {
            return reloc;
        }
        if self.final_exe == FinalArtifact::Executable && self.effective_target().is_linux() {
            return Reloc::Static;
        }
        machine::DEFAULT_RELOC
    }
}

#[cfg(test)]
mod tests {
    use axle_common::target::{Arch, Platform};

    use super::*;

    fn compiler_for(platform: Platform) -> Compiler {
        Compiler::new("reloc_test").with_target(Target {
            os: platform,
            arch: Arch::X86_64,
        })
    }

    /// A final ELF/Linux executable drops to `Static` so the linker can
    /// emit a non-PIE binary (`-no-pie`).
    #[test]
    fn test_reloc_mode_final_exe_linux_is_static() {
        let compiler = compiler_for(Platform::Linux).with_final_exe(FinalArtifact::Executable);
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
        let compiler = compiler_for(Platform::MacOs).with_final_exe(FinalArtifact::Executable);
        assert_eq!(compiler.reloc_mode(), machine::DEFAULT_RELOC);
    }

    /// Windows (COFF) is untouched by the ELF static policy.
    #[test]
    fn test_reloc_mode_final_exe_windows_stays_pic() {
        let compiler = compiler_for(Platform::Windows).with_final_exe(FinalArtifact::Executable);
        assert_eq!(compiler.reloc_mode(), machine::DEFAULT_RELOC);
    }

    /// The explicit `--pie` override (`with_reloc_mode(PIC)`) wins even on
    /// a final ELF/Linux executable that would otherwise go `Static`.
    #[test]
    fn test_reloc_mode_pic_override_wins_over_final_exe_linux() {
        let compiler = compiler_for(Platform::Linux)
            .with_final_exe(FinalArtifact::Executable)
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

    const EMPTY_BLOB: &[u8] = &[];
    const SMALL_BLOB: &[u8] = &[1, 2, 3, 4];

    /// A profiling build counts allocations through the same redirect as
    /// `--alloc-stats`: the memory half of a profile is read through it, so a
    /// profile that did not redirect would report no allocations at all.
    #[test]
    fn test_alloc_stats_is_on_for_a_profiling_build_alone() {
        let compiler = Compiler::new("p").with_profile(Profiling::On);
        assert!(compiler.profile());
        assert!(compiler.alloc_stats());
    }

    /// A new compiler has every intent off and no pinned unit count, so a plain
    /// build emits the same module it always did.
    #[test]
    fn test_new_compiler_leaves_every_intent_off() {
        let compiler = Compiler::new("p");
        assert!(!compiler.profile());
        assert!(!compiler.alloc_stats());
        assert!(compiler.codegen_units.is_none());
        assert_eq!(compiler.internal_linkage_default, DefaultLinkage::External);
    }

    /// An empty blob is ignored, because an empty stdlib blob would be folded as
    /// a module with no symbols and hide the missing-stdlib failure behind a
    /// link that appears to succeed.
    #[test]
    fn test_with_extra_bitcode_ignores_an_empty_blob() {
        let empty = Compiler::new("p").with_extra_bitcode(EMPTY_BLOB);
        assert!(empty.extra_bitcodes.is_empty());
        let filled = Compiler::new("p").with_extra_bitcode(SMALL_BLOB);
        assert_eq!(filled.extra_bitcodes.len(), 1);
    }

    /// Libraries and search paths keep the order they were given, since the
    /// linker resolves a library against the directories listed before it.
    #[test]
    fn test_link_config_keeps_libraries_and_paths_in_the_order_given() {
        let compiler = Compiler::new("p")
            .with_link_lib("SDL2")
            .with_link_lib("m")
            .with_lib_path("/opt/lib");
        let config = compiler.link_config();
        assert_eq!(config.libs, vec!["SDL2".to_string(), "m".to_string()]);
        assert_eq!(config.paths, vec!["/opt/lib".to_string()]);
    }

    /// The compiler builds for the host unless a target is named, and a named
    /// target replaces the host outright; a default that pointed at a fixed
    /// platform would cross-compile every ordinary build.
    #[test]
    fn test_effective_target_is_the_host_unless_a_target_is_named() {
        assert_eq!(Compiler::new("p").effective_target(), Target::host());
        let named = Target {
            os: Platform::Linux,
            arch: Arch::X86_64,
        };
        assert_eq!(
            Compiler::new("p").with_target(named).effective_target(),
            named
        );
    }

    /// The codegen-unit pin is stored as given; `None` must stay `None` so the
    /// size-derived default is restored rather than a single unit forced.
    #[test]
    fn test_with_codegen_units_stores_the_pinned_count_as_given() {
        assert_eq!(
            Compiler::new("p").with_codegen_units(Some(1)).codegen_units,
            Some(1)
        );
        assert!(Compiler::new("p")
            .with_codegen_units(Some(4))
            .with_codegen_units(None)
            .codegen_units
            .is_none());
    }
}
