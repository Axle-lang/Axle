//! Compilation pipeline orchestration.
//!
//! Chains all compilation passes:
//! 1. Lexical analysis (tokenize)
//! 2. Parsing (tokens → AST)
//! 3. Semantic analysis (type checking, name resolution)
//! 4. Memory safety analysis
//! 5. Code generation (AST → LLVM IR)
//!
//! Internal split:
//! - this file: pipeline options, embedded stdlib metadata cache,
//!   `run_analysis_pipeline` (passes 1-4), small convenience entry
//!   points (`run_pipeline*`, `run_check_pipeline*`), and the
//!   `analyze_capturing` test-facing driver.
//! - [`emit`]: output-artefact emission (`EmitKind`,
//!   `compile_to_binary*`, `compile_emit_with_opts`). Re-exported
//!   here so the public path `axle_cli::pipeline::EmitKind` stays
//!   unchanged.

mod emit;
pub(crate) mod front;
mod header;
mod workspace;

pub use workspace::{check_workspace, compile_workspace_emit};
mod profiling;

use std::mem;
use std::path::PathBuf;
use std::sync::OnceLock;

pub use emit::{
    compile_emit_unit, compile_emit_with_opts, compile_to_binary, compile_to_binary_with_opts,
    EmitKind,
};
pub(crate) use profiling::{make_profiler, render};

use axle_ast::Program;
use axle_common::target::TargetFacts;
use axle_common::Profiler;
use axle_diagnostics::SourceMap;
use axle_hir::stdlib_metadata::StdlibMetadata;

use axle_codegen::{Compiler, OptLevel, Reloc, TargetSpec};
use axle_lexer::tokenize_with_source;
use axle_sema::AnalyzeOptions;

use crate::errors;

/// Per-invocation pipeline knobs. Defaults match production
/// behaviour; opt-in flags surface from the CLI.
#[derive(Clone, Default)]
pub struct PipelineOptions {
    /// IR optimization level (`-O 0..3` from the CLI). The default is `O1`:
    /// every HIR transform, no LLVM pass pipeline. `O0` drops the optional HIR
    /// transforms as well, and is the level a differential asks about.
    pub opt_level: OptLevel,
    /// Verbosity level (`-v` count from the CLI). 0 = quiet
    /// (default), 1+ = print pass-by-pass timings to stderr.
    pub verbose: u8,
    /// When `Some`, print per-phase timings to stderr regardless
    /// of the `verbose` count. Mirrors `cargo --timings`-style
    /// instrumentation; the CLI sets this from a `--timings` flag.
    pub timings: bool,
    /// Cross-compilation override. When `Some`, codegen targets the
    /// supplied triple instead of the host. The CLI parses
    /// `--target <triple>` through [`TargetSpec::from_triple_str`]
    /// before populating this; an unknown triple is rejected at the
    /// CLI layer rather than reaching codegen.
    pub target: Option<TargetSpec>,
    /// External libraries to link beyond the runtime/system set
    /// (`--link-lib`, or the manifest `[link] libs`). Decorated per
    /// platform at link time.
    pub link_libs: Vec<String>,
    /// Directories searched for those libraries (`--lib-path`, or the
    /// manifest `[link] paths`).
    pub lib_paths: Vec<String>,
    /// Explicit `target-cpu` (`--target-cpu`). When `Some`, it overrides
    /// the host-tuned default and is threaded to codegen's machine
    /// constructors and per-fn attributes. `None` keeps the default.
    pub target_cpu: Option<String>,
    /// Explicit `target-features` (`--target-features`), paired with
    /// [`PipelineOptions::target_cpu`].
    pub target_features: Option<String>,
    /// Force position-independent code / a PIE executable (`--pie`),
    /// re-enabling ASLR on hardened distros. Default `false`: a final
    /// ELF/Linux executable links non-PIE (`-no-pie`) for smaller, faster
    /// relocations. Ignored on macOS / Windows (already PIC) and on the
    /// relocatable-artefact emit paths.
    pub pie: bool,
    /// Count the produced program's allocations (`--alloc-stats`). Redirects
    /// the linked module's allocator declarations onto the runtime's counting
    /// stand-ins, which report at exit. Default `false`, and `false` produces
    /// exactly the code it always did — the redirect *is* the instrumentation.
    pub alloc_stats: bool,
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
    /// What this build *is* — the facts a port's `when` is tested against.
    ///
    /// The same value decides two things that must never disagree: which
    /// triple codegen emits against, and which port of a module tree
    /// `axle_project` puts in the compilation unit. An explicit
    /// `--target` wins; with none, a build is for the host.
    ///
    /// Features are not in here, and deliberately: they are folded in
    /// per crate by the resolver, because a dependency's are declared in
    /// its manifest and asked for by the edge that names it. What the
    /// build's flags carry is [`PipelineOptions::features`], addressed to
    /// the root crate alone.
    /// The triple this build emits against: the one `--target` named, or the
    /// host. The same answer `axle_codegen`'s compiler reaches on its own
    /// side, spelled here so a driver that has to resolve something *for* the
    /// build — a staticlib path, a cache key's link line — asks one question
    /// rather than re-deciding it.
    pub fn effective_target(&self) -> TargetSpec {
        self.target.clone().unwrap_or_else(TargetSpec::host)
    }

    pub fn target_facts(&self) -> TargetFacts {
        match self.target.as_ref() {
            Some(t) => TargetFacts::new(t.platform, t.arch),
            None => TargetFacts::host(),
        }
    }

    /// Spend the program's own answer to the link line: a crate that writes
    /// `extern "C" from "user32" { … }` has named the libraries its symbols
    /// come from, and here that answer joins whatever the manifest and
    /// `--link-lib` already asked for. A name already on the list keeps its
    /// first position, so a manifest `[link]` entry and a block naming the same
    /// library link it once, and the DLL beside the binary is copied once.
    ///
    /// One door, because the driver reaches it from two: the single-source
    /// `compile_to_binary_with_opts` and the single-crate
    /// `compile_emit_unit` both analyse a program and then have to spend the
    /// libraries it declared. A second `extend` written out at either site
    /// is a second place to fix and a second place to forget — the workspace
    /// path, which spends its own `Front::link_libs` aggregate, is the third
    /// shape of the same step.
    pub fn spend_program_link_libs(&mut self, program: &Program) {
        for lib in &program.link_libs {
            if !self.link_libs.contains(lib) {
                self.link_libs.push(lib.clone());
            }
        }
    }
}

/// Deserialize the embedded `stdlib_meta.bin` once per process,
/// then prepend the runtime's metadata so sema sees both. The
/// bytes live in `axle_stdlib::STDLIB_METADATA` (produced by
/// `axle_stdlib/build.rs`) and `axle_runtime::RUNTIME_METADATA`
/// (produced by `axle_runtime/build.rs`); both are linked in via
/// `include_bytes!`.
///
/// The runtime side is empty until a follow-up populates
/// `runtime/lang` modules with real codegen output. The merge is
/// unconditional so the moment runtime starts emitting non-empty
/// metadata, user sema picks it up without further pipeline edits.
///
/// Panics on a stdlib deserialisation failure (the canonical
/// "binary is corrupt" case). An empty or unreadable
/// `RUNTIME_METADATA` is treated as "no runtime classes today".
fn stdlib_metadata() -> &'static StdlibMetadata {
    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut merged = StdlibMetadata::decode_checked(axle_stdlib::STDLIB_METADATA).expect(
            "stdlib_meta.bin embedded in this binary failed to deserialize or carries \
                 a stale schema. The axle binary is corrupted — please reinstall.",
        );
        // Empty `RUNTIME_METADATA` is the documented "no runtime classes"
        // state, but a *non-empty* blob that fails to deserialize means the
        // embedded bytes are corrupt — the same case as the stdlib blob
        // above, so fail loudly rather than dropping every runtime class.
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

/// Build a `Compiler` configured with the per-invocation pipeline
/// options (opt level + optional cross-compilation target).
/// Centralised so every emit path applies the same configuration —
/// adding a new knob only requires editing this one helper.
pub(super) fn make_compiler(path: &str, opts: &PipelineOptions) -> axle_codegen::Compiler {
    let mut compiler = Compiler::new(path)
        .with_opt_level(opts.opt_level)
        .with_internal_linkage_default(true)
        .with_extra_bitcode(axle_stdlib::STDLIB_BITCODE)
        .with_extra_bitcode(axle_runtime::RUNTIME_BITCODE)
        .with_native_ir_leaves(axle_runtime::RUNTIME_NATIVE_IR)
        .with_linkonce_ir_leaves(axle_runtime::RUNTIME_LINKONCE_IR)
        .with_target_cpu_attrs(opts.target_cpu.clone(), opts.target_features.clone())
        .with_alloc_stats(opts.alloc_stats)
        .with_profile(opts.profile)
        .with_codegen_units(opts.codegen_units);
    if let Some(target) = opts.target.clone() {
        compiler = compiler.with_target(target);
    }
    // `--pie` pins PIC explicitly; the override wins over the final-exe
    // intent set at the binary emit site, so the ELF link stays PIE.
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

/// Run the complete compilation pipeline.
///
/// Executes passes 1-5 (lex, parse, sema, safety, codegen).
/// Returns LLVM IR on success, or prints errors to stderr and returns Err on failure.
///
/// # Arguments
/// * `source` - Raw Axle source code
/// * `path` - File path (for error reporting)
///
/// # Returns
/// `Ok(ir)` if compilation succeeds (LLVM IR as string)
/// `Err(())` if any pass fails (errors already printed to stderr)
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
    let one = [axle_project::UnitFile {
        path: PathBuf::from(path),
        original: source.to_string(),
        sema_source: source.to_string(),
    }];
    run_pipeline_unit(&one, opts)
}

/// [`run_pipeline_with_opts`] over a resolved unit.
#[allow(clippy::result_unit_err)]
pub fn run_pipeline_unit(
    files: &[axle_project::UnitFile],
    opts: PipelineOptions,
) -> Result<String, ()> {
    let prof = Profiler::disabled();
    let (_program, hir, frames) =
        front::analyse_unit(files, opts.opt_level, &opts.target_facts(), &prof, true)?;

    let Some(entry) = front::entry_frame(&frames) else {
        return Err(());
    };
    // Pass 5: Code generation — HIR in, LLVM IR out.
    let ir = match make_compiler(&entry.path, &opts).compile_hir_to_ir_str(&hir) {
        Ok(llvm_ir) => llvm_ir,
        Err(codegen_errors) => {
            errors::print_codegen_errors(&front::source_index(&frames, entry), &codegen_errors);
            return Err(());
        }
    };

    Ok(ir)
}

/// Run a partial pipeline for type checking and semantic analysis (no codegen).
///
/// Executes passes 1-4 only. Useful for `axle check` command.
///
/// # Returns
/// `Ok(())` if checks pass
/// `Err(())` if any pass fails (errors already printed to stderr)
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
    // `axle check --verbose` reports the front-end pass timings (lex /
    // parse / sema sub-passes); there's no codegen on this path.
    let prof = make_profiler(&opts);
    let result =
        front::run_analysis_pipeline(source, path, opts.opt_level, &opts.target_facts(), &prof);
    render(&prof);
    result.map(|_| ())
}

/// [`run_check_pipeline_with_opts`] over a resolved unit — every module
/// under its own `SourceId`, so a diagnostic names the file it came from
/// and counts its lines from there.
#[allow(clippy::result_unit_err)]
pub fn run_check_pipeline_unit(
    files: &[axle_project::UnitFile],
    opts: PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(&opts);
    let result =
        front::run_analysis_pipeline_unit(files, opts.opt_level, &opts.target_facts(), &prof, true);
    render(&prof);
    result.map(|_| ())
}

/// Test-facing analysis driver: runs lex → parse → sema and returns
/// **typed** errors instead of printing them, so a harness can assert
/// on error codes (e.g. `EXPECT_ERROR: E0008`). The production path
/// goes through [`run_check_pipeline`], which prints to stderr and
/// returns `Result<(), ()>`.
pub enum AnalysisOutcome {
    Passed,
    Lexer(Vec<axle_lexer::LexError>),
    Parser(Vec<axle_parser::ParseError>),
    Sema(Vec<axle_sema::SemanticError>),
}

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
    let mut analyze_opts = AnalyzeOptions::with_stdlib(stdlib_metadata());
    // The cap `@vectorize(width: N)` is validated against is the
    // compiling machine's feature set (E0292), not the `--target`
    // triple's: the snapshot is scraped from the host CPU, and a
    // cross-compile therefore measures the wrong machine.
    analyze_opts.simd_capabilities = Some(axle_codegen::host_simd_capabilities());
    match axle_sema::analyze_with_opts(&program, analyze_opts) {
        Ok(_) => AnalysisOutcome::Passed,
        Err(es) => AnalysisOutcome::Sema(es),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pipeline_empty_program_rejects_no_main() {
        // Sema surfaces "no main function" as E0001 instead of
        // letting the linker fail late. Library compilation isn't
        // supported yet, so every user-facing source must carry
        // its own entry point.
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
        let program = Program::with_link_libs(
            Vec::new(),
            axle_ast::Span::new(0, 0),
            vec!["winmm".to_string(), "SDL2".to_string()],
        );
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
}
