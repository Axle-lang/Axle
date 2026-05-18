//! Output / artefact emission paths: `compile_to_binary`,
//! `compile_emit_with_opts`, and the `EmitKind` enum that selects
//! between binary / LLVM IR / bitcode / assembly / object / HIR /
//! AST dumps.

use super::{make_compiler, run_analysis_pipeline, PipelineOptions};
use crate::errors;
use axle_diagnostics::SourceMap;
use axle_lexer::tokenize_with_source;
use std::path::PathBuf;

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
            let dump = axle_sema::pretty::pretty_hir(&hir);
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
