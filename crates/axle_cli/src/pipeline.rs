//! Compilation pipeline orchestration.
//!
//! Chains all compilation passes:
//! 1. Lexical analysis (tokenize)
//! 2. Parsing (tokens → AST)
//! 3. Semantic analysis (type checking, name resolution)
//! 4. Memory safety analysis
//! 5. Code generation (AST → LLVM IR)

use crate::errors;
use axle_ast::Program;
use axle_codegen;
use axle_codegen::{OptLevel, TargetSpec};
use axle_diagnostics::SourceMap;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;
use axle_lexer::tokenize_with_source;
use axle_parser;
use axle_sema;
use axle_sema::AnalyzeOptions;
use std::path::PathBuf;
use std::sync::OnceLock;

/// Per-invocation pipeline knobs. Defaults match production
/// behaviour; opt-in flags surface from the CLI.
#[derive(Clone, Default)]
pub struct PipelineOptions {
    /// IR optimization level (`-O 0..3` from the CLI). Default
    /// `O0` keeps the legacy unoptimised pipeline.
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
        let mut merged = bincode::deserialize::<StdlibMetadata>(axle_stdlib::STDLIB_METADATA)
            .expect(
                "stdlib_meta.bin embedded in this binary failed to deserialize. \
                 The axle binary is corrupted — please reinstall.",
            );
        // Empty `RUNTIME_METADATA` = "no runtime classes today" (the
        // documented pre-population state). But a *non-empty* blob
        // that fails to deserialize means the embedded bytes are
        // corrupt — same "binary is corrupted" case as the stdlib
        // blob above, so fail loudly rather than silently dropping
        // every runtime class.
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            let runtime = bincode::deserialize::<StdlibMetadata>(axle_runtime::RUNTIME_METADATA)
                .expect(
                    "runtime_meta.bin embedded in this binary failed to deserialize. \
                     The axle binary is corrupted — please reinstall.",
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
fn run_analysis_pipeline(
    source: &str,
    path: &str,
    opts: PipelineOptions,
) -> Result<(Program, HirProgram), ()> {
    // Register the main source file so every emitted span carries a
    // real SourceId. The map is currently discarded after parse —
    // diagnostic rendering still reads the raw `source` string.
    // Future work: thread the SourceMap through error rendering
    // instead of passing `source: &str` separately.
    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(path), source.to_string());

    let timings_on = opts.timings || opts.verbose > 0;

    // Pass 1: Tokenize
    let t_lex = std::time::Instant::now();
    let tokens = match tokenize_with_source(source, source_id) {
        Ok(t) => t,
        Err(lex_errors) => {
            errors::print_lex_errors(path, source, &lex_errors);
            return Err(());
        }
    };
    if timings_on {
        eprintln!("[axle] lex     {:>8.2?}", t_lex.elapsed());
    }

    // Pass 2: Parse
    let t_parse = std::time::Instant::now();
    let program = match axle_parser::parse(tokens) {
        Ok(p) => p,
        Err(parse_errors) => {
            errors::print_parse_errors(path, source, &parse_errors);
            return Err(());
        }
    };
    if timings_on {
        eprintln!("[axle] parse   {:>8.2?}", t_parse.elapsed());
    }

    // Pass 3: Semantic analysis. Sema consumes the deserialised
    // stdlib metadata so user code sees real stdlib signatures;
    // `stdlib_metadata()` panics if the embedded blob is
    // unreadable rather than silently degrading to an inline shim.
    let t_sema = std::time::Instant::now();
    let mut analyze_opts = AnalyzeOptions::with_stdlib(stdlib_metadata());
    // Detect host SIMD capabilities so sema can reject
    // `@vectorize(width: N)` requests the target can't satisfy
    // (E0292). Cross-compilation via `--target` already routes
    // through codegen's TargetMachine; the per-triple feature
    // detection lands when the explicit-target path needs it.
    analyze_opts.simd_capabilities = Some(axle_codegen::host_simd_capabilities());
    let sema_result = axle_sema::analyze_with_opts(&program, analyze_opts);
    if timings_on {
        eprintln!("[axle] sema    {:>8.2?}", t_sema.elapsed());
    }
    let hir = match sema_result {
        Ok(hir) => hir,
        Err(sema_errors) => {
            errors::print_semantic_errors(path, source, &sema_errors);
            return Err(());
        }
    };

    Ok((program, hir))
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
/// Build a `Compiler` configured with the per-invocation pipeline
/// options (opt level + optional cross-compilation target).
/// Centralised so every emit path applies the same configuration —
/// adding a new knob only requires editing this one helper.
fn make_compiler(path: &str, opts: &PipelineOptions) -> axle_codegen::Compiler {
    let mut compiler = axle_codegen::Compiler::new(path).with_opt_level(opts.opt_level);
    if let Some(target) = opts.target.clone() {
        compiler = compiler.with_target(target);
    }
    compiler
}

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
    let (_program, hir) = run_analysis_pipeline(source, path, opts.clone())?;

    // Pass 5: Code generation — HIR in, LLVM IR out.
    let ir = match make_compiler(path, &opts).compile_hir_to_ir_str(&hir) {
        Ok(llvm_ir) => llvm_ir,
        Err(codegen_errors) => {
            errors::print_codegen_errors(path, source, &codegen_errors);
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
    run_analysis_pipeline(source, path, opts)?;
    Ok(())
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
    use axle_diagnostics::SourceMap;
    use axle_lexer::tokenize_with_source;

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

/// Compile directly to a binary without IR string round-trip.
///
/// Executes passes 1-5 (lex, parse, sema, safety, codegen) and emits to binary directly.
/// This avoids parsing errors from IR export/import cycles.
///
/// # Arguments
/// * `source` - Raw Axle source code
/// * `path` - File path (for error reporting)
/// * `output` - Output binary path
///
/// # Returns
/// `Ok(())` if compilation succeeds
/// `Err(())` if any pass fails (errors already printed to stderr)
#[allow(clippy::result_unit_err)]
pub fn compile_to_binary(source: &str, path: &str, output: &str) -> Result<(), ()> {
    compile_to_binary_with_opts(source, path, output, PipelineOptions::default())
}

/// Variant of [`compile_to_binary`] that accepts pipeline knobs.
#[allow(clippy::result_unit_err)]
pub fn compile_to_binary_with_opts(
    source: &str,
    path: &str,
    output: &str,
    opts: PipelineOptions,
) -> Result<(), ()> {
    let (_program, hir) = run_analysis_pipeline(source, path, opts.clone())?;

    // Pass 5: Code generation and emit directly to binary
    let output_path = std::path::PathBuf::from(output);
    match make_compiler(path, &opts).compile_hir_to_binary(&hir, &output_path) {
        Ok(()) => Ok(()),
        Err(codegen_errors) => {
            errors::print_codegen_errors(path, source, &codegen_errors);
            Err(())
        }
    }
}

/// What artefact `axle build --emit=…` should produce. The default
/// (`Binary`) preserves the legacy pipeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EmitKind {
    #[default]
    Binary,
    Llvm,
    Bitcode,
    /// Native assembly text (`.s`).
    Asm,
    /// Native object file (`.o` / `.obj`), pre-link.
    Object,
    Hir,
    /// AST debug dump (provisional `{:#?}` — same shape as `Hir`).
    Ast,
}

/// Run the pipeline up to codegen and write the chosen artefact to
/// `output`. Replaces the binary-only path when the user passes
/// `--emit={llvm,bitcode,hir}`.
#[allow(clippy::result_unit_err)]
pub fn compile_emit_with_opts(
    source: &str,
    path: &str,
    output: &str,
    emit: EmitKind,
    opts: PipelineOptions,
) -> Result<(), ()> {
    let (_program, hir) = run_analysis_pipeline(source, path, opts.clone())?;

    match emit {
        EmitKind::Binary => {
            let output_path = std::path::PathBuf::from(output);
            match make_compiler(path, &opts).compile_hir_to_binary(&hir, &output_path) {
                Ok(()) => Ok(()),
                Err(codegen_errors) => {
                    errors::print_codegen_errors(path, source, &codegen_errors);
                    Err(())
                }
            }
        }
        EmitKind::Llvm => {
            let ir = match make_compiler(path, &opts).compile_hir_to_ir_str(&hir) {
                Ok(ir) => ir,
                Err(codegen_errors) => {
                    errors::print_codegen_errors(path, source, &codegen_errors);
                    return Err(());
                }
            };
            std::fs::write(output, ir).map_err(|e| {
                eprintln!("error: failed to write {}: {}", output, e);
            })
        }
        EmitKind::Bitcode => {
            let bytes = match make_compiler(path, &opts).compile_hir_to_bitcode(&hir) {
                Ok(bytes) => bytes,
                Err(codegen_errors) => {
                    errors::print_codegen_errors(path, source, &codegen_errors);
                    return Err(());
                }
            };
            std::fs::write(output, bytes).map_err(|e| {
                eprintln!("error: failed to write {}: {}", output, e);
            })
        }
        EmitKind::Hir => {
            // Provisional: a dedicated pretty-printer is queued.
            // `{:#?}` is verbose but readable enough to debug HIR
            // shape end-to-end.
            let dump = format!("{:#?}\n", hir);
            std::fs::write(output, dump).map_err(|e| {
                eprintln!("error: failed to write {}: {}", output, e);
            })
        }
        EmitKind::Asm => {
            let output_path = std::path::PathBuf::from(output);
            match make_compiler(path, &opts).compile_hir_to_asm(&hir, &output_path) {
                Ok(()) => Ok(()),
                Err(codegen_errors) => {
                    errors::print_codegen_errors(path, source, &codegen_errors);
                    Err(())
                }
            }
        }
        EmitKind::Object => {
            let output_path = std::path::PathBuf::from(output);
            match make_compiler(path, &opts).compile_hir_to_object(&hir, &output_path) {
                Ok(()) => Ok(()),
                Err(codegen_errors) => {
                    errors::print_codegen_errors(path, source, &codegen_errors);
                    Err(())
                }
            }
        }
        EmitKind::Ast => {
            // `--emit=ast` runs only through lex+parse. Re-parse here
            // so the ast pretty-print matches the analysis pipeline's
            // input even when the analysis above filtered nothing.
            let dump = match emit_ast(source, path) {
                Ok(dump) => dump,
                Err(()) => return Err(()),
            };
            std::fs::write(output, dump).map_err(|e| {
                eprintln!("error: failed to write {}: {}", output, e);
            })
        }
    }
}

/// Run the lex + parse phases and return a pretty-printed AST as a
/// debug dump. Errors are surfaced through the standard pipeline
/// diagnostic path.
fn emit_ast(source: &str, path: &str) -> Result<String, ()> {
    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(path), source.to_string());
    let tokens = match tokenize_with_source(source, source_id) {
        Ok(tokens) => tokens,
        Err(lex_errors) => {
            errors::print_lex_errors(path, source, &lex_errors);
            return Err(());
        }
    };
    let program = match axle_parser::parse(tokens) {
        Ok(program) => program,
        Err(parse_errors) => {
            errors::print_parse_errors(path, source, &parse_errors);
            return Err(());
        }
    };
    Ok(format!("{:#?}\n", program))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pipeline_empty_program() {
        let source = "// empty";
        let result = run_pipeline(source, "test.axle");
        // Empty program should succeed (no declarations)
        assert!(result.is_ok());
    }

    #[test]
    fn test_check_pipeline_empty_program() {
        let source = "// empty";
        let result = run_check_pipeline(source, "test.axle");
        assert!(result.is_ok());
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
        let source = "void main() { return"; // Missing ;
        let result = run_pipeline(source, "test.axle");
        assert!(result.is_err());
    }

    #[test]
    fn test_check_pipeline_parse_error() {
        let source = "void main() {";
        let result = run_check_pipeline(source, "test.axle");
        assert!(result.is_err());
    }
}
