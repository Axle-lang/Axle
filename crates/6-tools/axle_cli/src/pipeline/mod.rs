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
mod front;
mod header;
mod workspace;

pub use workspace::{check_workspace, compile_workspace_emit};
mod profiling;

pub use emit::{compile_emit_with_opts, compile_to_binary, compile_to_binary_with_opts, EmitKind};
pub(crate) use profiling::{make_profiler, render};

use crate::errors;
use axle_ast::Program;
use axle_codegen::{OptLevel, TargetSpec};
use axle_common::target::TargetFacts;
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
    /// How many object files the binary path builds the program from
    /// (`--codegen-units`). `None` lets codegen size the split from the
    /// program's weight and the machine's parallelism; `Some(1)` pins the
    /// single-module build.
    /// Features `--features` asks the **root** crate to enable.
    ///
    /// The root and no further: a feature is declared in the manifest it
    /// belongs to, so a flag that enabled one everywhere would turn on a
    /// name in a crate that means something else by it. A dependency's
    /// features are asked for in the `[dependencies]` edge that names it.
    pub features: Vec<String>,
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
    pub fn target_facts(&self) -> TargetFacts {
        match self.target.as_ref() {
            Some(t) => TargetFacts::new(t.platform, t.arch),
            None => TargetFacts::host(),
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
    facts: &TargetFacts,
    prof: &axle_common::Profiler,
) -> Result<(Program, HirProgram), ()> {
    run_analysis_pipeline_with_entry(source, path, opt, facts, prof, true)
}

/// The same pipeline, told whether an entry point is required.
///
/// `require_entry` is false for the artefact that *is* a library: an
/// object file. Demanding `main` there would be demanding an entry point
/// of something whose whole purpose is to be linked into someone else's —
/// and the refusal arrives with a hint ("add `fn main()`") that is wrong
/// for what the author asked for.
pub(super) fn run_analysis_pipeline_with_entry(
    source: &str,
    path: &str,
    opt: OptLevel,
    facts: &TargetFacts,
    prof: &axle_common::Profiler,
    require_entry: bool,
) -> Result<(Program, HirProgram), ()> {
    let one = [axle_project::UnitFile {
        path: PathBuf::from(path),
        original: source.to_string(),
        sema_source: source.to_string(),
    }];
    run_analysis_pipeline_unit(&one, opt, facts, prof, require_entry)
}

/// The analysis pipeline over a whole unit: every file lexed and parsed
/// under its own `SourceId`, then one sema run over the appended
/// declarations.
pub(super) fn run_analysis_pipeline_unit(
    files: &[axle_project::UnitFile],
    opt: OptLevel,
    facts: &TargetFacts,
    prof: &axle_common::Profiler,
    require_entry: bool,
) -> Result<(Program, HirProgram), ()> {
    let mut source_map = SourceMap::new();
    let (program, frames) = front::parse_unit(files, &mut source_map, prof)?;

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
    // The same facts that pick a port's files pick a declaration's
    // `@target`: one target, one program, whichever granularity the
    // author wrote the condition at.
    analyze_opts.target = Some(facts.clone());
    analyze_opts = analyze_opts.with_require_main(require_entry);
    let sema_result = prof.time("sema", 0, || {
        axle_sema::analyze_with_opts(&program, analyze_opts)
    });
    let hir = match sema_result {
        Ok(hir) => hir,
        Err(sema_errors) => {
            let (path, text) = frames
                .first()
                .map(|f| (f.path.as_str(), f.original.as_str()))
                .unwrap_or(("", ""));
            let mut index = errors::SourceIndex::with_fallback(path, text);
            for f in &frames {
                index.push(f.id, &f.path, &f.original);
            }
            errors::print_semantic_errors(&index, &sema_errors);
            return Err(());
        }
    };

    Ok((program, hir))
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
        &opts.target_facts(),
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
    let result = run_analysis_pipeline(source, path, opts.opt_level, &opts.target_facts(), &prof);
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
        run_analysis_pipeline_unit(files, opts.opt_level, &opts.target_facts(), &prof, true);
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
