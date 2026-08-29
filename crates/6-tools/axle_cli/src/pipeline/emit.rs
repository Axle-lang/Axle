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

/// Collapse a codegen result into the pipeline's `Result<(), ()>`:
/// on success hand the produced artefact to `consume`; on failure
/// render the typed codegen errors through the standard diagnostic
/// path. Every `--emit=…` arm funnels through here so the Ok/Err
/// shape lives once.
fn consume_codegen<T>(
    result: Result<T, Vec<axle_codegen::CodegenError>>,
    sources: &errors::SourceIndex,
    consume: impl FnOnce(T) -> Result<(), ()>,
) -> Result<(), ()> {
    match result {
        Ok(value) => consume(value),
        Err(codegen_errors) => {
            errors::print_codegen_errors(sources, &codegen_errors);
            Err(())
        }
    }
}

/// Write a produced artefact to `output`, surfacing an I/O failure as
/// an `error:` line and `Err(())`. Shared by every file-emitting arm.
fn write_artifact(output: &str, bytes: impl AsRef<[u8]>) -> Result<(), ()> {
    std::fs::write(output, bytes).map_err(|e| {
        eprintln!("error: failed to write {}: {}", output, e);
    })
}

/// What artefact `axle build --emit=…` should produce. The default
/// (`Binary`) preserves the legacy pipeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EmitKind {
    #[default]
    Binary,
    Llvm,
    /// Textual LLVM IR **as codegen emits it**, before the LLVM pass pipeline
    /// runs. `Llvm` prints the optimised module — even below `-O2`, where the
    /// canonicalisation set still promotes allocas and folds trivial callees —
    /// so this is the one that answers "what did Axle actually produce".
    LlvmRaw,
    Bitcode,
    /// Native assembly text (`.s`).
    Asm,
    /// Native object file (`.o` / `.obj`), pre-link.
    Object,
    Hir,
    /// AST debug dump (provisional `{:#?}` — same shape as `Hir`).
    Ast,
    /// A C header (`.h`) declaring this program's `extern "C"` exports,
    /// and the `extern "C"` records their signatures name.
    Header,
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
    let (program, hir) =
        run_analysis_pipeline(source, path, opts.opt_level, &opts.target_facts(), &prof)?;
    // A source that says where its symbols come from (`extern "C" from
    // "user32" { … }`) has answered the link line's question, and this is
    // where that answer is spent. Appended to whatever the manifest and
    // `--link-lib` already asked for; `link_flags` de-duplicates.
    let mut opts = opts;
    opts.link_libs.extend(program.link_libs.iter().cloned());

    // Pass 5: Code generation and emit directly to binary
    let output_path = std::path::PathBuf::from(output);
    let result = prof.time(CODEGEN, 0, || {
        make_compiler(path, &opts)
            .with_final_exe(true)
            .compile_hir_to_binary(&hir, &output_path, Some(&prof))
    });
    render(&prof);
    consume_codegen(result, &errors::SourceIndex::single(path, source), |()| {
        Ok(())
    })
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
    // An object file is a library: it is linked into someone else's program,
    // and that program brings the entry point. Requiring one here would
    // refuse the artefact for lacking the very thing its consumer supplies.
    let needs_entry = !matches!(emit, EmitKind::Object | EmitKind::Header);
    let (_program, hir) = super::run_analysis_pipeline_with_entry(
        source,
        path,
        opts.opt_level,
        &opts.target_facts(),
        &prof,
        needs_entry,
    )?;
    let sources = errors::SourceIndex::single(path, source);
    let outcome = emit_hir(&hir, &sources, source, path, output, emit, &opts, &prof);
    render(&prof);
    outcome
}

/// Emit the chosen artefact from an already-analysed [`HirProgram`].
/// Shared by the single-source [`compile_emit_with_opts`] and the
/// workspace [`super::compile_workspace_emit_with_opts`] paths — the only
/// difference between them is how the `hir` is produced. `sources` frames
/// any codegen diagnostic (rare; internal errors) against the file its
/// span belongs to; `source` / `path` drive the `--emit=ast` re-parse and
/// the LLVM module name.
#[allow(clippy::result_unit_err, clippy::too_many_arguments)]
pub(super) fn emit_hir(
    hir: &axle_hir::HirProgram,
    sources: &errors::SourceIndex,
    source: &str,
    path: &str,
    output: &str,
    emit: EmitKind,
    opts: &PipelineOptions,
    prof: &axle_common::Profiler,
) -> Result<(), ()> {
    match emit {
        EmitKind::Binary => {
            let output_path = PathBuf::from(output);
            let result = prof.time(CODEGEN, 0, || {
                make_compiler(path, opts)
                    .with_final_exe(true)
                    .compile_hir_to_binary(hir, &output_path, Some(prof))
            });
            consume_codegen(result, sources, |()| {
                deploy_link_dlls(opts, &output_path);
                Ok(())
            })
        }
        EmitKind::Llvm => {
            let ir = prof.time(CODEGEN, 0, || {
                make_compiler(path, opts).compile_hir_to_ir_str(hir)
            });
            consume_codegen(ir, sources, |ir| write_artifact(output, ir))
        }
        EmitKind::LlvmRaw => {
            let ir = prof.time(CODEGEN, 0, || {
                make_compiler(path, opts).compile_hir_to_ir_str_raw(hir)
            });
            consume_codegen(ir, sources, |ir| write_artifact(output, ir))
        }
        EmitKind::Bitcode => {
            let bytes = prof.time(CODEGEN, 0, || {
                make_compiler(path, opts).compile_hir_to_bitcode(hir)
            });
            // Strip inkwell's trailing nul terminator so the `.bc` file is a
            // clean bitcode stream a strict reader (llvm-dis, `clang -flto`)
            // accepts — the in-memory blobs keep the nul for inkwell's own
            // round-trip.
            consume_codegen(bytes, sources, |bytes| {
                write_artifact(output, axle_codegen::bitcode_bytes_for_file(&bytes))
            })
        }
        EmitKind::Hir => write_artifact(output, axle_sema::pretty::pretty_hir(hir)),
        EmitKind::Asm => {
            let output_path = std::path::PathBuf::from(output);
            let result = prof.time(CODEGEN, 0, || {
                make_compiler(path, opts).compile_hir_to_asm(hir, &output_path)
            });
            consume_codegen(result, sources, |()| Ok(()))
        }
        // No codegen: the header is what the program already declared,
        // spelled in C. Nothing here consults the target.
        EmitKind::Header => {
            let stem = std::path::Path::new(output)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("axle");
            let text = super::header::render(hir, stem);
            std::fs::write(output, text).map_err(|e| {
                eprintln!("error: could not write {output}: {e}");
            })
        }
        EmitKind::Object => {
            let output_path = std::path::PathBuf::from(output);
            let result = prof.time(CODEGEN, 0, || {
                make_compiler(path, opts).compile_hir_to_object(hir, &output_path)
            });
            consume_codegen(result, sources, |()| Ok(()))
        }
        EmitKind::Ast => {
            // `--emit=ast` runs only through lex+parse. Re-parse here
            // so the ast pretty-print matches the analysis pipeline's
            // input even when the analysis above filtered nothing.
            match emit_ast(source, path) {
                Ok(dump) => write_artifact(output, dump),
                Err(()) => Err(()),
            }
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
