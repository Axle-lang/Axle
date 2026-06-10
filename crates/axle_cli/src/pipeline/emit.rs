//! Output / artefact emission paths: `compile_to_binary`,
//! `compile_emit_with_opts`, and the `EmitKind` enum that selects
//! between binary / LLVM IR / bitcode / assembly / object / HIR /
//! AST dumps.

use super::{make_compiler, make_profiler, render, run_analysis_pipeline, PipelineOptions};
use crate::errors;
use axle_diagnostics::SourceMap;
use axle_lexer::tokenize_with_source;
use std::path::PathBuf;

/// `--verbose` label for the whole HIR → binary phase (its sub-phases
/// are labelled inside `Compiler::compile_hir_to_binary`).
const CODEGEN: &str = "codegen";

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
    let prof = make_profiler(&opts);
    let (_program, hir) = run_analysis_pipeline(source, path, &prof)?;

    // Pass 5: Code generation and emit directly to binary
    let output_path = std::path::PathBuf::from(output);
    let result = prof.time(CODEGEN, 0, || {
        make_compiler(path, &opts).compile_hir_to_binary(&hir, &output_path, Some(&prof))
    });
    render(&prof);
    match result {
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
    let prof = make_profiler(&opts);
    let (_program, hir) = run_analysis_pipeline(source, path, &prof)?;

    let outcome = match emit {
        EmitKind::Binary => {
            let output_path = PathBuf::from(output);
            let result = prof.time(CODEGEN, 0, || {
                make_compiler(path, &opts).compile_hir_to_binary(&hir, &output_path, Some(&prof))
            });
            match result {
                Ok(()) => {
                    deploy_link_dlls(&opts, &output_path);
                    Ok(())
                }
                Err(codegen_errors) => {
                    errors::print_codegen_errors(path, source, &codegen_errors);
                    Err(())
                }
            }
        }
        EmitKind::Llvm => {
            let ir = prof.time(CODEGEN, 0, || {
                make_compiler(path, &opts).compile_hir_to_ir_str(&hir)
            });
            match ir {
                Ok(ir) => std::fs::write(output, ir).map_err(|e| {
                    eprintln!("error: failed to write {}: {}", output, e);
                }),
                Err(codegen_errors) => {
                    errors::print_codegen_errors(path, source, &codegen_errors);
                    Err(())
                }
            }
        }
        EmitKind::Bitcode => {
            let bytes = prof.time(CODEGEN, 0, || {
                make_compiler(path, &opts).compile_hir_to_bitcode(&hir)
            });
            match bytes {
                Ok(bytes) => std::fs::write(output, bytes).map_err(|e| {
                    eprintln!("error: failed to write {}: {}", output, e);
                }),
                Err(codegen_errors) => {
                    errors::print_codegen_errors(path, source, &codegen_errors);
                    Err(())
                }
            }
        }
        EmitKind::Hir => {
            let dump = axle_sema::pretty::pretty_hir(&hir);
            std::fs::write(output, dump).map_err(|e| {
                eprintln!("error: failed to write {}: {}", output, e);
            })
        }
        EmitKind::Asm => {
            let output_path = std::path::PathBuf::from(output);
            let result = prof.time(CODEGEN, 0, || {
                make_compiler(path, &opts).compile_hir_to_asm(&hir, &output_path)
            });
            match result {
                Ok(()) => Ok(()),
                Err(codegen_errors) => {
                    errors::print_codegen_errors(path, source, &codegen_errors);
                    Err(())
                }
            }
        }
        EmitKind::Object => {
            let output_path = std::path::PathBuf::from(output);
            let result = prof.time(CODEGEN, 0, || {
                make_compiler(path, &opts).compile_hir_to_object(&hir, &output_path)
            });
            match result {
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
    };
    render(&prof);
    outcome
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

/// Copy each linked library's runtime DLL next to the produced
/// executable, so a `[link]`-dependent binary runs in place without
/// PATH surgery: for every `[link]` / `--link-lib` entry, the first
/// `<lib>.dll` found in the configured `--lib-path` directories is
/// copied beside `output`. A library with no DLL in the search dirs
/// is silently fine — static and system libraries resolve at link
/// time and need no sidecar. A copy that fails is surfaced as a
/// warning (the build itself succeeded; only in-place running is
/// affected).
fn deploy_link_dlls(opts: &PipelineOptions, output: &std::path::Path) {
    let dest_dir = match output.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    for lib in &opts.link_libs {
        let stem = lib.strip_suffix(".lib").unwrap_or(lib);
        let dll_name = format!("{stem}.dll");
        for dir in &opts.lib_paths {
            let src = std::path::Path::new(dir).join(&dll_name);
            if !src.is_file() {
                continue;
            }
            let dst = dest_dir.join(&dll_name);
            // Re-building into the DLL's own directory: nothing to do.
            let same = match (src.canonicalize(), dst.canonicalize()) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            };
            if !same {
                if let Err(e) = std::fs::copy(&src, &dst) {
                    eprintln!(
                        "warning: could not deploy {} next to {}: {}",
                        dll_name,
                        output.display(),
                        e
                    );
                }
            }
            break;
        }
    }
}
