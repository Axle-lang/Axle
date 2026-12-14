//! Compilation pipeline orchestration: lex, parse, sema (which includes the
//! ownership analysis), then codegen from the HIR.
//!
//! - this file: pipeline options, the embedded stdlib metadata cache, the
//!   [`Compiler`] configuration ([`make_compiler`]), the convenience entry points
//!   (`run_pipeline*`, `run_check_pipeline*`) and the [`analyze_capturing`]
//!   test-facing driver.
//! - [`deep_check`]: `axle check --deep`, the analysis half plus a verified
//!   lowering to LLVM IR.
//! - [`front`]: the analysis half (`run_analysis_pipeline`, `analyse_unit`).
//! - [`emit`]: artefact emission ([`EmitKind`], `compile_to_binary*`,
//!   [`compile_emit_with_opts`]), re-exported here as the public path.

mod checks;
mod decisions;
mod deep_check;
mod emit;
pub(crate) mod front;
mod header;
mod profiling;
mod workspace;

use std::mem;
use std::path::PathBuf;
use std::sync::OnceLock;

pub use deep_check::{lower_and_verify, run_deep_check_pipeline_unit, CheckDepth};
pub use emit::{
    compile_emit_unit, compile_emit_with_opts, compile_to_binary, compile_to_binary_with_opts,
    EmitKind,
};
pub(crate) use profiling::{make_profiler, render};
pub use workspace::{check_workspace, compile_workspace_emit, deep_check_workspace};

use axle_common::target::{Target, TargetFacts};
use axle_common::{Profiler, SimdCapabilities};
use axle_diagnostics::SourceMap;

use axle_hir::program::HirProgram;
use axle_hir_exports::StdlibMetadata;

use axle_codegen::{
    AllocStats, Compiler, DefaultLinkage, NativeLeaves, NativeTuning, OptLevel, Profiling, Reloc,
};
use axle_lexer::tokenize_with_source;
use axle_sema::{AnalyzeOptions, UnreachedBodies};

use crate::errors;

/// Per-invocation pipeline knobs. Defaults match production
/// behaviour; opt-in flags surface from the CLI.
#[derive(Clone, Default)]
pub struct PipelineOptions {
    /// IR optimization level (`-O 0..3` from the CLI). The default is `O1`:
    /// every HIR transform, plus LLVM's canonicalisation spec and cost-model
    /// inliner. `O0` drops the optional HIR transforms and every LLVM pass.
    pub opt_level: OptLevel,
    /// Verbosity level (`-v` count from the CLI). 0 = quiet
    /// (default), 1+ = print pass-by-pass timings to stderr.
    pub verbose: u8,
    /// Print per-phase timings to stderr regardless of the `verbose` count
    /// (`--timings`).
    pub timings: bool,
    /// Cross-compilation override: codegen targets this triple instead of the
    /// host. The CLI parses `--target <triple>` through
    /// [`Target::from_triple`], so an unknown triple is rejected before
    /// codegen.
    pub target: Option<Target>,
    /// External libraries to link beyond the runtime/system set
    /// (`--link-lib`, or the manifest `[link] libs`). Decorated per
    /// platform at link time.
    pub link_libs: Vec<String>,
    /// Directories searched for those libraries (`--lib-path`, or the
    /// manifest `[link] paths`).
    pub lib_paths: Vec<String>,
    /// Explicit `target-cpu` (`--target-cpu`), overriding the target's portable
    /// baseline in codegen's machine constructors and per-fn attributes. The
    /// literal `native` selects host tuning rather than naming a CPU. `None`
    /// keeps the baseline.
    pub target_cpu: Option<String>,
    /// Explicit `target-features` (`--target-features`), paired with
    /// [`PipelineOptions::target_cpu`].
    pub target_features: Option<String>,
    /// Force position-independent code and a PIE executable (`--pie`),
    /// re-enabling ASLR on hardened distros. Without it a final ELF/Linux
    /// executable links non-PIE (`-no-pie`) for smaller relocations. Ignored on
    /// macOS / Windows (already PIC) and on the relocatable-artefact emit paths.
    pub pie: bool,
    /// Count the produced program's allocations (`--alloc-stats`). Redirects
    /// the linked module's allocator declarations onto the runtime's counting
    /// stand-ins, which report at exit; off emits no instrumentation.
    pub alloc_stats: bool,
    /// Whether an optimised host build folds the runtime's native leaves into
    /// the module. Folded by default; out of line, the emitted IR is the same
    /// for one target whatever machine built the compiler.
    pub native_leaves: NativeLeaves,
    /// Emit the profiler's entry / exit hooks, and charge this build's
    /// allocations to the call path that made them.
    ///
    /// Set by `axle profile`, which builds a throwaway binary; a build a user
    /// asked for never carries them.
    pub profile: bool,
    /// Features `--features` asks the **root** crate to enable.
    ///
    /// The root and no further: a feature is declared in the manifest it
    /// belongs to, so a flag that enabled one everywhere would turn on a
    /// name in a crate that means something else by it. A dependency's
    /// features are asked for in the `[dependencies]` edge that names it.
    pub features: Vec<String>,
    /// How many object files the binary path builds the program from
    /// (`--codegen-units`). `None` lets codegen size the split from the
    /// program's weight and the machine's parallelism; `Some(1)` pins the
    /// single-module build; a larger count is bounded by codegen's ceiling
    /// and by the number of bodies to split.
    pub codegen_units: Option<usize>,
}

impl PipelineOptions {
    /// The triple this build emits against: the one `--target` named, or the
    /// host. It is the answer `axle_codegen`'s compiler reaches on its own, so
    /// a driver resolving something *for* the build (a staticlib path, a cache
    /// key's link line) asks one question rather than re-deciding it.
    pub fn effective_target(&self) -> Target {
        self.target.unwrap_or_else(Target::host)
    }

    /// What this build *is* — the facts a port's `when` is tested against.
    ///
    /// The same value decides which triple codegen emits against and which port
    /// of a module tree `axle_project` puts in the compilation unit, so the two
    /// never disagree. An explicit `--target` wins; with none, a build is for
    /// the host.
    ///
    /// Features are not in here: the resolver folds them in per crate, because
    /// a dependency's are declared in its manifest and asked for by the edge
    /// that names it. The build's flags carry [`PipelineOptions::features`],
    /// addressed to the root crate alone.
    pub fn target_facts(&self) -> TargetFacts {
        TargetFacts::from(self.effective_target())
    }

    /// The SIMD capabilities of the code this build emits, from the same
    /// `--target`, `--target-cpu` and `--target-features` [`make_compiler`]
    /// hands codegen, so sema's lane widths and FMA licence match the
    /// functions' instruction set and not the compiling machine's (unless
    /// `--target-cpu native` says so).
    pub fn simd_capabilities(&self) -> SimdCapabilities {
        target_compiler("simd_capabilities", self).simd_capabilities()
    }

    /// Join the libraries the program's `extern "C" from "…"` blocks named
    /// ([`HirProgram::link_libs`], published by sema for this target) to what
    /// the manifest and `--link-lib` asked for, de-duplicated in first-seen
    /// order.
    ///
    /// One door for the driver's three paths (single source, single crate,
    /// workspace); the list is taken as sema left it.
    pub fn spend_program_link_libs(&mut self, hir: &HirProgram) {
        for lib in &hir.link_libs {
            if !self.link_libs.contains(lib) {
                self.link_libs.push(lib.clone());
            }
        }
    }
}

/// The embedded stdlib metadata, decoded once per process, with the runtime's
/// modules ahead of it so sema sees both. The blobs are
/// `axle_stdlib::STDLIB_METADATA` and `axle_runtime::RUNTIME_METADATA`, each
/// produced by its crate's `build.rs` and linked in with `include_bytes!`.
///
/// The runtime side may be empty; the merge is unconditional, so metadata a
/// runtime emits reaches user sema without a pipeline edit.
///
/// A corrupt or stale-schema blob panics with an `expect` naming it: the binary
/// is damaged and reinstalling is the fix.
fn stdlib_metadata() -> &'static StdlibMetadata {
    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut merged = StdlibMetadata::decode_checked(axle_stdlib::STDLIB_METADATA).expect(
            "stdlib_meta.bin embedded in this binary failed to deserialize or carries \
                 a stale schema. The axle binary is corrupted — please reinstall.",
        );

        // An empty blob means "no runtime classes"; a non-empty one that fails
        // to decode is corrupt like the stdlib blob, so fail loudly rather than
        // dropping every runtime class.
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            let runtime = StdlibMetadata::decode_checked(axle_runtime::RUNTIME_METADATA).expect(
                "runtime_meta.bin embedded in this binary failed to deserialize or carries \
                     a stale schema. The axle binary is corrupted — please reinstall.",
            );
            let mut runtime_modules = runtime.modules;
            runtime_modules.extend(mem::take(&mut merged.modules));
            merged.modules = runtime_modules;
        }
        merged
    })
}

/// The `--target-cpu` value meaning "the machine compiling", which
/// [`make_compiler`] turns into host tuning instead of handing LLVM a literal
/// CPU name that names no CPU.
const NATIVE_TARGET_CPU: &str = "native";

/// The `(cpu, features, native_tuning)` a `PipelineOptions`' `--target-cpu` /
/// `--target-features` resolve to.
///
/// `native` drops out of the CPU axis and raises host tuning, so codegen's
/// host-tuned branch answers. Every other spelling and any `--target-features`
/// pass through unchanged; a features-only override keeps whatever CPU axis the
/// build default chose.
fn resolve_cpu_attrs(opts: &PipelineOptions) -> (Option<String>, Option<String>, NativeTuning) {
    if opts.target_cpu.as_deref() == Some(NATIVE_TARGET_CPU) {
        (None, opts.target_features.clone(), NativeTuning::Host)
    } else {
        (
            opts.target_cpu.clone(),
            opts.target_features.clone(),
            NativeTuning::Portable,
        )
    }
}

/// A [`Compiler`] carrying only the target axes of `opts`: the triple, the CPU,
/// the feature string and the host-tuning request.
///
/// The one place those four are decided, so the compiler that emits the build
/// ([`make_compiler`]) and the one that answers which SIMD capabilities sema
/// plans against ([`PipelineOptions::simd_capabilities`]) cannot name
/// different targets.
fn target_compiler(name: &str, opts: &PipelineOptions) -> Compiler {
    let (cpu, features, native_tuning) = resolve_cpu_attrs(opts);
    let compiler = Compiler::new(name)
        .with_native_tuning(native_tuning)
        .with_target_cpu_attrs(cpu, features);
    match opts.target {
        Some(target) => compiler.with_target(target),
        None => compiler,
    }
}

/// The [`Compiler`] every emit path uses, configured from `opts`: target axes,
/// optimisation level, the embedded stdlib and runtime bitcode and native
/// leaves, instrumentation intents, codegen units, and link libraries. One
/// helper so a new knob is added once.
pub(super) fn make_compiler(path: &str, opts: &PipelineOptions) -> axle_codegen::Compiler {
    let mut compiler = target_compiler(path, opts)
        .with_opt_level(opts.opt_level)
        .with_internal_linkage_default(DefaultLinkage::Internal)
        .with_extra_bitcode(axle_stdlib::STDLIB_BITCODE)
        .with_extra_bitcode(axle_runtime::RUNTIME_BITCODE)
        .with_native_ir_leaves(axle_runtime::RUNTIME_NATIVE_IR)
        .with_linkonce_ir_leaves(axle_runtime::RUNTIME_LINKONCE_IR)
        .with_vector_kernel_leaves(axle_runtime::RUNTIME_VECTOR_KERNEL_IR)
        .with_alloc_stats(AllocStats::requested(opts.alloc_stats))
        .with_native_leaves(opts.native_leaves)
        .with_profile(Profiling::requested(opts.profile))
        .with_codegen_units(opts.codegen_units);
    // The explicit PIC wins over the final-exe intent the binary emit site
    // sets, so the ELF link stays PIE.
    if opts.pie {
        compiler = compiler.with_reloc_mode(Reloc::Pic);
    }

    for lib in &opts.link_libs {
        compiler = compiler.with_link_lib(lib.clone());
    }

    for dir in &opts.lib_paths {
        compiler = compiler.with_lib_path(dir.clone());
    }
    compiler
}

/// Analyse and compile `source` (named `path` in diagnostics) to LLVM IR text.
///
/// `Err(())` means a phase failed and its errors are already on stderr.
#[allow(clippy::result_unit_err)]
pub fn run_pipeline(source: &str, path: &str) -> Result<String, ()> {
    run_pipeline_with_opts(source, path, PipelineOptions::default())
}

/// Variant of [`run_pipeline`] that accepts pipeline knobs.
#[allow(clippy::result_unit_err)]
pub fn run_pipeline_with_opts(
    source: &str,
    path: &str,
    opts: PipelineOptions,
) -> Result<String, ()> {
    let one = [axle_project::unit::UnitFile {
        path: PathBuf::from(path),
        original: source.to_string(),
        sema_source: source.to_string(),
    }];
    run_pipeline_unit(&one, opts)
}

/// [`run_pipeline_with_opts`] over a resolved unit.
#[allow(clippy::result_unit_err)]
pub fn run_pipeline_unit(
    files: &[axle_project::unit::UnitFile],
    opts: PipelineOptions,
) -> Result<String, ()> {
    let prof = Profiler::disabled();
    let (_program, hir, frames) = front::analyse_unit(
        files,
        opts.opt_level,
        &opts.target_facts(),
        opts.simd_capabilities(),
        &prof,
        true,
        UnreachedBodies::Kept,
    )?;

    let Some(entry) = front::entry_frame(&frames) else {
        return Err(());
    };

    // Codegen: HIR in, LLVM IR text out.
    let ir = match make_compiler(&entry.path, &opts).compile_hir_to_ir_str(&hir) {
        Ok(llvm_ir) => llvm_ir,
        Err(codegen_errors) => {
            errors::print_codegen_errors(&front::source_index(&frames, entry), &codegen_errors);
            return Err(());
        }
    };

    Ok(ir)
}

/// Run the analysis half only (no codegen), for `axle check`.
///
/// `Err(())` means a phase failed and its errors are already on stderr.
#[allow(clippy::result_unit_err)]
pub fn run_check_pipeline(source: &str, path: &str) -> Result<(), ()> {
    run_check_pipeline_with_opts(source, path, PipelineOptions::default())
}

/// Variant of [`run_check_pipeline`] that accepts pipeline knobs.
#[allow(clippy::result_unit_err)]
pub fn run_check_pipeline_with_opts(
    source: &str,
    path: &str,
    opts: PipelineOptions,
) -> Result<(), ()> {
    // `axle check --verbose` reports the front-end timings; there is no
    // codegen on this path.
    let prof = make_profiler(&opts);
    let result = front::run_analysis_pipeline(
        source,
        path,
        opts.opt_level,
        &opts.target_facts(),
        opts.simd_capabilities(),
        &prof,
        UnreachedBodies::Kept,
    );
    render(&prof);
    result.map(|_| ())
}

/// [`run_check_pipeline_with_opts`] over a resolved unit — every module
/// under its own `SourceId`, so a diagnostic names the file it came from
/// and counts its lines from there.
#[allow(clippy::result_unit_err)]
pub fn run_check_pipeline_unit(
    files: &[axle_project::unit::UnitFile],
    opts: PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(&opts);
    let result = front::run_analysis_pipeline_unit(
        files,
        opts.opt_level,
        &opts.target_facts(),
        opts.simd_capabilities(),
        &prof,
        true,
    );
    render(&prof);
    result.map(|_| ())
}

/// How [`analyze_capturing`] ended: the typed errors of the phase that failed.
pub enum AnalysisOutcome {
    /// Lex, parse and sema all passed.
    Passed,
    /// Lexing failed.
    Lexer(Vec<axle_lexer::LexError>),
    /// Parsing failed.
    Parser(Vec<axle_parser::ParseError>),
    /// Sema rejected the program.
    Sema(Vec<axle_sema::SemanticError>),
}

/// Test-facing analysis driver: lex → parse → sema, returning **typed** errors
/// instead of printing them, so a harness can assert on error codes (e.g.
/// `EXPECT_ERROR: E0008`). The production path is [`run_check_pipeline`], which
/// prints to stderr.
pub fn analyze_capturing(source: &str, path: &str) -> AnalysisOutcome {
    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(path), source.to_string());

    let tokens = match tokenize_with_source(source, source_id) {
        Ok(t) => t,
        Err(es) => return AnalysisOutcome::Lexer(es),
    };

    let program = match axle_parser::parse(tokens) {
        Ok(p) => p,
        Err(es) => return AnalysisOutcome::Parser(es),
    };

    // Plans without the `x86-64-v3` runtime copy a default build adds: the copy
    // answers what the original answers, so no diagnostic differs, and a
    // harness that only asserts on error codes skips minting it.
    let analyze_opts = AnalyzeOptions::with_stdlib(stdlib_metadata());
    match axle_sema::analyze_with_opts(&program, analyze_opts) {
        Ok(_) => AnalysisOutcome::Passed,
        Err(es) => AnalysisOutcome::Sema(es),
    }
}

#[cfg(test)]
mod tests {
    use axle_common::target::{Arch, Platform};
    use axle_common::RuntimeUpgrade;

    use super::*;

    #[test]
    fn test_pipeline_empty_program_rejects_no_main() {
        // Sema surfaces "no main function" as E0001 instead of letting the
        // linker fail late: every user-facing source carries its own entry
        // point.
        let source = "// empty";
        let result = run_pipeline(source, "test.axle");
        assert!(result.is_err());
    }

    /// A library the manifest lists and an `extern "C" from` block names too
    /// reaches the link line once, at the manifest's position; a new one joins
    /// after it.
    #[test]
    fn test_spend_program_link_libs_keeps_each_name_once_in_first_seen_order() {
        let mut opts = PipelineOptions {
            link_libs: vec!["SDL2".to_string()],
            ..PipelineOptions::default()
        };
        let program = {
            let mut hir = HirProgram::new();
            hir.link_libs = vec!["winmm".to_string(), "SDL2".to_string()];
            hir
        };
        opts.spend_program_link_libs(&program);
        opts.spend_program_link_libs(&program);
        assert_eq!(
            opts.link_libs,
            vec!["SDL2".to_string(), "winmm".to_string()]
        );
    }

    #[test]
    fn test_check_pipeline_empty_program_rejects_no_main() {
        let source = "// empty";
        let result = run_check_pipeline(source, "test.axle");
        assert!(result.is_err());
    }

    #[test]
    fn test_pipeline_lex_error() {
        // Invalid token
        let source = "@@@";
        let result = run_pipeline(source, "test.axle");
        assert!(result.is_err());
    }

    #[test]
    fn test_pipeline_parse_error() {
        let source = "fn main() : void { return"; // Missing ;
        let result = run_pipeline(source, "test.axle");
        assert!(result.is_err());
    }

    #[test]
    fn test_check_pipeline_parse_error() {
        let source = "fn main() : void {";
        let result = run_check_pipeline(source, "test.axle");
        assert!(result.is_err());
    }

    /// `--target-cpu native` must not reach codegen as a literal CPU name: it
    /// raises the host-tuning request and leaves the CPU axis to the compiler's
    /// host branch.
    #[test]
    fn test_resolve_cpu_attrs_native_selects_host_tuning_and_drops_the_literal() {
        let opts = PipelineOptions {
            target_cpu: Some("native".to_string()),
            ..PipelineOptions::default()
        };
        let (cpu, features, native) = resolve_cpu_attrs(&opts);
        assert_eq!(cpu, None, "`native` is not a CPU name to hand to LLVM");
        assert_eq!(features, None);
        assert_eq!(
            native,
            NativeTuning::Host,
            "`native` must raise the host-tuning request"
        );
    }

    /// Any other `--target-cpu`, and any `--target-features`, pass through
    /// untouched and leave the host-tuning request off.
    #[test]
    fn test_resolve_cpu_attrs_explicit_name_passes_through() {
        let opts = PipelineOptions {
            target_cpu: Some("znver3".to_string()),
            target_features: Some("+avx2".to_string()),
            ..PipelineOptions::default()
        };
        let (cpu, features, native) = resolve_cpu_attrs(&opts);
        assert_eq!(cpu.as_deref(), Some("znver3"));
        assert_eq!(features.as_deref(), Some("+avx2"));
        assert_eq!(
            native,
            NativeTuning::Portable,
            "an explicit CPU is not a host-tuning request"
        );
    }

    /// Sema plans lanes against `simd_capabilities`, and the functions are
    /// stamped by the compiler `make_compiler` builds: the two must answer one
    /// target for every combination of the flags.
    #[test]
    fn test_simd_capabilities_agree_with_the_compiler_the_build_emits_with() {
        let foreign = Target {
            os: Platform::Linux,
            arch: match Target::host().arch {
                Arch::X86_64 => Arch::Aarch64,
                Arch::Aarch64 => Arch::X86_64,
            },
        };
        let spellings = [
            PipelineOptions::default(),
            PipelineOptions {
                target_cpu: Some("native".to_string()),
                ..PipelineOptions::default()
            },
            PipelineOptions {
                target_cpu: Some("znver3".to_string()),
                target_features: Some("+avx2".to_string()),
                ..PipelineOptions::default()
            },
            PipelineOptions {
                target_features: Some("+avx2,+fma".to_string()),
                ..PipelineOptions::default()
            },
            PipelineOptions {
                target: Some(foreign),
                target_cpu: Some("native".to_string()),
                ..PipelineOptions::default()
            },
        ];
        for opts in spellings {
            assert_eq!(
                opts.simd_capabilities(),
                make_compiler("agreement", &opts).simd_capabilities(),
                "target_cpu={:?} target_features={:?} target={}",
                opts.target_cpu,
                opts.target_features,
                opts.target.is_some()
            );
        }
    }

    /// Sema reads the role bindings from the embedded blob and codegen from
    /// `StdlibMetadata::with_defaults`. A binding the blob moves without the
    /// defaults following sends codegen to a symbol the stdlib no longer
    /// defines, which only the link would report.
    #[test]
    fn test_embedded_role_bindings_agree_with_the_codegen_defaults() {
        let embedded = stdlib_metadata();
        let defaults = StdlibMetadata::with_defaults();
        assert!(
            !embedded.internal_functions.is_empty(),
            "the embedded blob binds no role, so there is nothing to compare"
        );
        for (role, binding) in &embedded.internal_functions {
            assert_eq!(
                defaults.internal_functions.get(role),
                Some(binding),
                "role {role:?} is bound differently by the embedded stdlib and by the codegen defaults"
            );
        }
    }

    /// The registers sema plans for are the baseline's. The one difference
    /// allowed is the `x86-64-v3` copy a default x86-64 build carries: a path
    /// that never asked (a test, the editor) goes without it, and the copy
    /// answers what the original answers, so no result can tell them apart.
    #[test]
    fn test_no_flag_build_resolves_to_the_baseline_simd_capabilities() {
        let options = PipelineOptions::default();
        let default_build = options.simd_capabilities();
        assert_eq!(
            SimdCapabilities {
                runtime_upgrade: RuntimeUpgrade::None,
                ..default_build
            },
            SimdCapabilities::baseline(),
            "a flag-less build, less its runtime upgrade, must plan against the baseline capabilities"
        );
        // The oracle is the build's own target answering for a build that names
        // no CPU and no features, not an architecture this test spells out.
        let expected_upgrade =
            SimdCapabilities::from_target(options.effective_target().arch, None, None)
                .runtime_upgrade;

        assert_eq!(default_build.runtime_upgrade, expected_upgrade);
    }

    /// With no flags, nothing is invented here: the compiler's own default
    /// (the target's baseline) answers, and host tuning stays off.
    #[test]
    fn test_resolve_cpu_attrs_no_flags_leaves_the_default_to_codegen() {
        let (cpu, features, native) = resolve_cpu_attrs(&PipelineOptions::default());
        assert_eq!(cpu, None);
        assert_eq!(features, None);
        assert_eq!(
            native,
            NativeTuning::Portable,
            "a no-flag build must not tune for the host"
        );
    }
}
