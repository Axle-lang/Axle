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
mod profiling;

pub use emit::{compile_emit_with_opts, compile_to_binary, compile_to_binary_with_opts, EmitKind};
pub(crate) use profiling::{make_profiler, render};

use crate::errors;
use axle_ast::Program;
use axle_codegen::{OptLevel, TargetSpec};
use axle_diagnostics::SourceMap;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;
use axle_lexer::tokenize_with_source;
use axle_sema::AnalyzeOptions;
use std::path::PathBuf;
use std::sync::OnceLock;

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
        // Empty `RUNTIME_METADATA` = "no runtime classes today" (the
        // documented pre-population state). But a *non-empty* blob
        // that fails to deserialize means the embedded bytes are
        // corrupt — same "binary is corrupted" case as the stdlib
        // blob above, so fail loudly rather than silently dropping
        // every runtime class.
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            let runtime = StdlibMetadata::decode_checked(axle_runtime::RUNTIME_METADATA).expect(
                "runtime_meta.bin embedded in this binary failed to deserialize or carries \
                     a stale schema. The axle binary is corrupted — please reinstall.",
            );
            let mut runtime_modules = runtime.modules;
            runtime_modules.extend(std::mem::take(&mut merged.modules));
            merged.modules = runtime_modules;
        }
        merged
    })
}

/// Run passes 1-4 (lex, parse, sema, safety) and return both programs.
///
/// # Arguments
/// * `source` - Raw Axle source code
/// * `path` - File path (for error reporting)
///
/// # Returns
/// `Ok((program, hir))` if all passes succeed
/// `Err(())` if any pass fails (errors already printed to stderr)
#[allow(clippy::result_unit_err)]
pub(super) fn run_analysis_pipeline(
    source: &str,
    path: &str,
    opt: OptLevel,
    prof: &axle_common::Profiler,
) -> Result<(Program, HirProgram), ()> {
    // Register the main source file so every emitted span carries a
    // real SourceId. The map is discarded after parse — diagnostic
    // rendering reads the raw `source` string directly.
    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(path), source.to_string());

    // Pass 1: Tokenize
    let tokens = match prof.time("lex", 0, || tokenize_with_source(source, source_id)) {
        Ok(t) => t,
        Err(lex_errors) => {
            errors::print_lex_errors(path, source, &lex_errors);
            return Err(());
        }
    };

    // Pass 2: Parse
    let program = match prof.time("parse", 0, || axle_parser::parse(tokens)) {
        Ok(p) => p,
        Err(parse_errors) => {
            errors::print_parse_errors(path, source, &parse_errors);
            return Err(());
        }
    };

    // Pass 3: Semantic analysis. Sema consumes the deserialised
    // stdlib metadata so user code sees real stdlib signatures;
    // `stdlib_metadata()` panics if the embedded blob is
    // unreadable rather than silently degrading to an inline shim.
    // The profiler is threaded in so each sema pass / analysis reports
    // its own time + RSS (depth 1/2 under the `sema` total below).
    // The level reaches sema here and nowhere else: `enables_hir_transforms`
    // is what makes `-O0` one fewer HIR rewrite rather than only a smaller
    // LLVM pipeline.
    let mut analyze_opts = AnalyzeOptions::with_stdlib(stdlib_metadata())
        .with_profiler(prof)
        .with_optional_passes(opt.enables_hir_transforms());
    // Detect host SIMD capabilities so sema can reject
    // `@vectorize(width: N)` requests the target can't satisfy
    // (E0292). Cross-compilation via `--target` already routes
    // through codegen's TargetMachine; the per-triple feature
    // detection lands when the explicit-target path needs it.
    analyze_opts.simd_capabilities = Some(axle_codegen::host_simd_capabilities());
    let sema_result = prof.time("sema", 0, || {
        axle_sema::analyze_with_opts(&program, analyze_opts)
    });
    let hir = match sema_result {
        Ok(hir) => hir,
        Err(sema_errors) => {
            errors::print_semantic_errors(&errors::SourceIndex::single(path, source), &sema_errors);
            return Err(());
        }
    };

    Ok((program, hir))
}

/// Compile a resolved workspace (≥2 crates) to the requested artefact.
///
/// Parses each crate's merged source, runs crate-aware
/// [`axle_sema::analyze_workspace`] into one `HirProgram`, then emits via
/// the shared HIR-emit path.
///
/// Every crate is registered in **one** [`SourceMap`], so each carries a
/// distinct [`SourceId`] and a diagnostic raised in a dependency frames
/// against that dependency's own text. Sharing one id across crates would
/// index one crate's byte offsets into another's source, and print a real
/// line of the wrong file.
///
/// # Errors
/// `Err(())` if any crate fails to lex / parse / analyse, or codegen
/// fails — diagnostics are printed to stderr first.
#[allow(clippy::result_unit_err)]
pub fn compile_workspace_emit(
    sources: &[axle_project::CrateSource],
    root: axle_hir::CrateId,
    output: &str,
    emit: EmitKind,
    opts: &PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(opts);
    let mut crate_inputs = Vec::with_capacity(sources.len());
    let mut source_map = SourceMap::new();
    let mut crate_ids = Vec::with_capacity(sources.len());
    let mut paths = Vec::with_capacity(sources.len());
    let mut root_index = 0usize;
    for (i, cs) in sources.iter().enumerate() {
        let pseudo = format!("{}/src", cs.name);
        let sid = source_map.add_file(PathBuf::from(&pseudo), cs.source.clone());
        let tokens = match tokenize_with_source(&cs.source, sid) {
            Ok(t) => t,
            Err(es) => {
                errors::print_lex_errors(&pseudo, &cs.source, &es);
                return Err(());
            }
        };
        let program = match axle_parser::parse(tokens) {
            Ok(p) => p,
            Err(es) => {
                errors::print_parse_errors(&pseudo, &cs.source, &es);
                return Err(());
            }
        };
        if cs.id == root {
            root_index = i;
        }
        crate_ids.push(sid);
        paths.push(pseudo);
        crate_inputs.push(axle_sema::CrateInput {
            id: cs.id,
            name: cs.name.clone(),
            deps: cs.deps.clone(),
            is_root: cs.id == root,
            program,
        });
    }
    let root_path = paths[root_index].as_str();
    let root_src = sources[root_index].source.as_str();
    // Synthesised nodes carry `SourceId::ANONYMOUS`; frame those against
    // the root crate rather than dropping the report.
    let mut source_index = errors::SourceIndex::with_fallback(root_path, root_src);
    for (i, cs) in sources.iter().enumerate() {
        source_index.push(crate_ids[i], paths[i].as_str(), cs.source.as_str());
    }

    let mut analyze_opts = AnalyzeOptions::with_stdlib(stdlib_metadata())
        .with_profiler(&prof)
        .with_optional_passes(opts.opt_level.enables_hir_transforms());
    analyze_opts.simd_capabilities = Some(axle_codegen::host_simd_capabilities());
    let hir = match prof.time("sema", 0, || {
        axle_sema::analyze_workspace(&crate_inputs, analyze_opts)
    }) {
        Ok(h) => h,
        Err(es) => {
            errors::print_semantic_errors(&source_index, &es);
            return Err(());
        }
    };

    let outcome = emit::emit_hir(
        &hir,
        &source_index,
        root_src,
        root_path,
        output,
        emit,
        opts,
        &prof,
    );
    render(&prof);
    outcome
}

/// Build a `Compiler` configured with the per-invocation pipeline
/// options (opt level + optional cross-compilation target).
/// Centralised so every emit path applies the same configuration —
/// adding a new knob only requires editing this one helper.
pub(super) fn make_compiler(path: &str, opts: &PipelineOptions) -> axle_codegen::Compiler {
    let mut compiler = axle_codegen::Compiler::new(path)
        .with_opt_level(opts.opt_level)
        .with_internal_linkage_default(true)
        .with_extra_bitcode(axle_stdlib::STDLIB_BITCODE)
        .with_extra_bitcode(axle_runtime::RUNTIME_BITCODE)
        .with_native_ir_leaves(axle_runtime::RUNTIME_NATIVE_IR)
        .with_linkonce_ir_leaves(axle_runtime::RUNTIME_LINKONCE_IR)
        .with_target_cpu_attrs(opts.target_cpu.clone(), opts.target_features.clone())
        .with_alloc_stats(opts.alloc_stats);
    if let Some(target) = opts.target.clone() {
        compiler = compiler.with_target(target);
    }
    // `--pie` pins PIC explicitly; the override wins over the final-exe
    // intent set at the binary emit site, so the ELF link stays PIE.
    if opts.pie {
        compiler = compiler.with_reloc_mode(axle_codegen::RelocMode::PIC);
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
    let (_program, hir) = run_analysis_pipeline(
        source,
        path,
        opts.opt_level,
        &axle_common::Profiler::disabled(),
    )?;

    // Pass 5: Code generation — HIR in, LLVM IR out.
    let ir = match make_compiler(path, &opts).compile_hir_to_ir_str(&hir) {
        Ok(llvm_ir) => llvm_ir,
        Err(codegen_errors) => {
            errors::print_codegen_errors(
                &errors::SourceIndex::single(path, source),
                &codegen_errors,
            );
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
    let result = run_analysis_pipeline(source, path, opts.opt_level, &prof);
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
    // Detect host SIMD capabilities so sema can reject
    // `@vectorize(width: N)` requests the target can't satisfy
    // (E0292). Cross-compilation via `--target` already routes
    // through codegen's TargetMachine; the per-triple feature
    // detection lands when the explicit-target path needs it.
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
