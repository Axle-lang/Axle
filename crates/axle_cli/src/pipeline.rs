//! Compilation pipeline orchestration.
//!
//! Chains all compilation passes:
//! 1. Lexical analysis (tokenize)
//! 2. Parsing (tokens → AST)
//! 3. Semantic analysis (type checking, name resolution)
//! 4. Memory safety analysis
//! 5. Code generation (AST → LLVM IR)

use crate::errors;
use axle_ast::{tokenize_with_source, Program};
use axle_codegen;
use axle_common::SourceMap;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_memory::SafetyAnalyzer;
use axle_parser;
use axle_sema::{self, TypedProgram};
use std::path::PathBuf;
use std::sync::OnceLock;

/// Deserialize the embedded `stdlib_meta.bin` (audit §6.4) once
/// per process. The bytes live in `axle_stdlib::STDLIB_METADATA`
/// — produced by `axle_stdlib/build.rs` and linked in through
/// `include_bytes!`. On a schema-version mismatch or any other
/// decode failure we fall back to `None` so the pipeline can use
/// the inline fallback; a panic here would make a broken stdlib
/// kill every user compilation.
fn stdlib_metadata() -> Option<&'static StdlibMetadata> {
    static CELL: OnceLock<Option<StdlibMetadata>> = OnceLock::new();
    CELL.get_or_init(|| {
        bincode::deserialize::<StdlibMetadata>(axle_stdlib::STDLIB_METADATA).ok()
    })
    .as_ref()
}

/// Run passes 1-4 (lex, parse, sema, safety) and return both programs.
///
/// # Arguments
/// * `source` - Raw Axle source code
/// * `path` - File path (for error reporting)
///
/// # Returns
/// `Ok((program, typed_program))` if all passes succeed
/// `Err(())` if any pass fails (errors already printed to stderr)
#[allow(clippy::result_unit_err)]
fn run_analysis_pipeline(source: &str, path: &str) -> Result<(Program, TypedProgram), ()> {
    // Register the main source file so every emitted span carries a
    // real SourceId (audit §4). The map is currently discarded after
    // parse — diagnostic rendering still reads the raw `source`
    // string. Future work: thread the SourceMap through error
    // rendering instead of passing `source: &str` separately.
    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(path), source.to_string());

    // Pass 1: Tokenize
    let tokens = match tokenize_with_source(source, source_id) {
        Ok(t) => t,
        Err(lex_errors) => {
            errors::print_lex_errors(path, source, &lex_errors);
            return Err(());
        }
    };

    // Pass 2: Parse
    let program = match axle_parser::parse(tokens) {
        Ok(p) => p,
        Err(parse_errors) => {
            errors::print_parse_errors(path, source, &parse_errors);
            return Err(());
        }
    };

    // Pass 3: Semantic analysis. When the embedded
    // `stdlib_meta.bin` deserializes cleanly, sema consumes the
    // real stdlib metadata instead of the inline fallback (audit
    // §6.4 + §10.5). Otherwise we fall back to the hardcoded
    // shim so broken stdlib metadata doesn't stop user
    // compilation.
    let sema_result = match stdlib_metadata() {
        Some(meta) => axle_sema::analyze_with_stdlib(&program, meta.clone()),
        None => axle_sema::analyze(&program),
    };
    let typed_program = match sema_result {
        Ok(tp) => tp,
        Err(sema_errors) => {
            errors::print_semantic_errors(path, source, &sema_errors);
            return Err(());
        }
    };

    // Pass 4: Memory safety analysis
    let mut safety_analyzer = SafetyAnalyzer::new();
    if let Err(safety_errors) = safety_analyzer.analyze(&typed_program) {
        errors::print_safety_errors(path, source, &safety_errors);
        return Err(());
    }

    Ok((program, typed_program))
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
    let (_program, typed_program) = run_analysis_pipeline(source, path)?;

    // Pass 5: Code generation (the typed program carries resolved_type
    // and the NodeId-keyed auxiliary maps consumed by codegen).
    let ir = match axle_codegen::Compiler::new(path).compile_to_ir(&typed_program) {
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
    run_analysis_pipeline(source, path)?;
    Ok(())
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
    let (_program, typed_program) = run_analysis_pipeline(source, path)?;

    // Pass 5: Code generation and emit directly to binary
    let output_path = std::path::PathBuf::from(output);
    match axle_codegen::Compiler::new(path).compile_to_binary(&typed_program, &output_path) {
        Ok(()) => Ok(()),
        Err(codegen_errors) => {
            errors::print_codegen_errors(path, source, &codegen_errors);
            Err(())
        }
    }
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
