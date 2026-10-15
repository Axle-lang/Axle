//! Output / artefact emission paths: `compile_to_binary`,
//! `compile_emit_with_opts`, and the `EmitKind` enum that selects
//! between binary / LLVM IR / bitcode / assembly / object / HIR /
//! AST dumps.

use std::fs;
use std::path::{Path, PathBuf};

use axle_hir::decision::Decision;
use axle_sema::pretty;

use super::decisions;
use super::front::{self, run_analysis_pipeline};
use super::{header, make_compiler, make_profiler, render, PipelineOptions};
use crate::{errors, profile_map};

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
    fs::write(output, bytes).map_err(|e| {
        eprintln!("error: failed to write {}: {}", output, e);
    })
}

/// What artefact `axle build --emit=…` should produce. The default
/// (`Binary`) is the ordinary build pipeline.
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
    /// The decision journal — what sema concluded and refused, at every
    /// instrumented site. Produced by the analysis itself (`axle_hir::decision`
    /// records only while a recorder is live), so this arm is the one whose
    /// output is built *during* [`compile_emit_unit`], not from the `HirProgram`
    /// the other arms read.
    Decisions,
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
    let (_, hir) = run_analysis_pipeline(
        source,
        path,
        opts.opt_level,
        &opts.target_facts(),
        opts.simd_capabilities(),
        &prof,
    )?;
    let mut opts = opts;
    opts.spend_program_link_libs(&hir);

    // Pass 5: Code generation and emit directly to binary
    let output_path = PathBuf::from(output);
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
    let one = [axle_project::UnitFile {
        path: PathBuf::from(path),
        original: source.to_string(),
        sema_source: source.to_string(),
    }];
    compile_emit_unit(&one, output, emit, opts)
}

/// [`compile_emit_with_opts`] over a resolved unit — each module under
/// its own `SourceId`, so a codegen diagnostic frames against the file it
/// belongs to and `--emit=ast` prints the tree the analysis was handed.
#[allow(clippy::result_unit_err)]
pub fn compile_emit_unit(
    files: &[axle_project::UnitFile],
    output: &str,
    emit: EmitKind,
    opts: PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(&opts);
    // An object file is a library: it is linked into someone else's program,
    // and that program brings the entry point. Requiring one here would
    // refuse the artefact for lacking the very thing its consumer supplies.
    let needs_entry = !matches!(emit, EmitKind::Object | EmitKind::Header);
    // The journal is filled by the analysis, and only while a recorder is live,
    // so the bracket has to span `analyse_unit` rather than the emission that
    // reads the log. Only this arm opens one — the others read the `HirProgram`
    // and have no recorder live, so `record` writes nothing for them.
    let recorder = if emit == EmitKind::Decisions {
        axle_hir::decision::recorder()
    } else {
        None
    };
    let analysed = front::analyse_unit(
        files,
        opts.opt_level,
        &opts.target_facts(),
        opts.simd_capabilities(),
        &prof,
        needs_entry,
    );
    let journal = recorder.map(|r| r.take()).unwrap_or_default();
    let (program, hir, frames) = analysed?;
    let mut opts = opts;
    opts.spend_program_link_libs(&hir);
    let Some(entry) = front::entry_frame(&frames) else {
        return Err(());
    };
    let sources = front::source_index(&frames, entry);
    let outcome = emit_hir(EmitRequest {
        hir: &hir,
        sources: &sources,
        program: &program,
        path: &entry.path,
        output,
        emit,
        opts: &opts,
        prof: &prof,
        decisions: &journal,
    });
    render(&prof);
    outcome
}

/// Everything one [`emit_hir`] call reads: the analysed program, where the
/// chosen artefact goes, and the machinery every arm reaches for.
///
/// Named rather than positional so the two `&str` destinations — `path` (the
/// module name) and `output` (the file) — cannot be swapped at a call site, and
/// `emit` reads beside the artefact it selects. Both callers, the single-source
/// and the workspace path, build the same bundle; only how `hir` is produced
/// differs.
pub(super) struct EmitRequest<'a> {
    /// The analysed HIR every arm lowers or dumps.
    pub hir: &'a axle_hir::HirProgram,
    /// Frames a codegen diagnostic (rare; internal errors) against its file.
    pub sources: &'a errors::SourceIndex<'a>,
    /// The parsed tree `--emit=ast` prints.
    pub program: &'a axle_ast::Program,
    /// Names the LLVM module and the compiler's diagnostic frame.
    pub path: &'a str,
    /// Where the chosen artefact is written.
    pub output: &'a str,
    /// Which artefact to produce.
    pub emit: EmitKind,
    /// The pipeline knobs the arms consult: opt level, target, link libs,
    /// profile.
    pub opts: &'a PipelineOptions,
    /// Times each arm's codegen phase.
    pub prof: &'a axle_common::Profiler,
    /// The journal the analysis filled, read only by the `Decisions` arm; the
    /// other arms ignore it.
    pub decisions: &'a [Decision],
}

/// Emit the chosen artefact from the [`EmitRequest`]'s already-analysed
/// program. Shared by the single-source [`compile_emit_with_opts`] and the
/// workspace [`super::compile_workspace_emit`] paths.
#[allow(clippy::result_unit_err)]
pub(super) fn emit_hir(req: EmitRequest<'_>) -> Result<(), ()> {
    let EmitRequest {
        hir,
        sources,
        program,
        path,
        output,
        emit,
        opts,
        prof,
        decisions,
    } = req;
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
                // The profiler's function table, written beside the artefact
                // and only for the build that asked for the hooks. This is
                // the one place the compiler's function ids and the
                // `SourceMap`'s file and line are both in hand.
                if opts.profile {
                    profile_map::write(hir, sources, &output_path);
                }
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
        EmitKind::Hir => write_artifact(output, pretty::pretty_hir(hir)),
        EmitKind::Asm => {
            let output_path = PathBuf::from(output);
            let result = prof.time(CODEGEN, 0, || {
                make_compiler(path, opts).compile_hir_to_asm(hir, &output_path)
            });
            consume_codegen(result, sources, |()| Ok(()))
        }
        // No codegen: the header is what the program already declared,
        // spelled in C. Nothing here consults the target.
        EmitKind::Header => {
            let stem = Path::new(output)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("axle");
            let text = header::render(hir, stem);
            fs::write(output, text).map_err(|e| {
                eprintln!("error: could not write {output}: {e}");
            })
        }
        EmitKind::Object => {
            let output_path = PathBuf::from(output);
            let result = prof.time(CODEGEN, 0, || {
                make_compiler(path, opts).compile_hir_to_object(hir, &output_path)
            });
            consume_codegen(result, sources, |()| Ok(()))
        }
        EmitKind::Ast => {
            // The tree the analysis was handed, printed as it stands: a
            // re-parse could only differ from it.
            write_artifact(output, format!("{program:#?}\n"))
        }
        // The journal the analysis filled, not the `HirProgram`: a refusal is a
        // record of what a pass concluded, and only the recorder saw it live.
        EmitKind::Decisions => write_artifact(output, decisions::render(decisions)),
    }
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
fn deploy_link_dlls(opts: &PipelineOptions, output: &Path) {
    let dest_dir = match output.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    for lib in &opts.link_libs {
        let stem = lib.strip_suffix(".lib").unwrap_or(lib);
        let dll_name = format!("{stem}.dll");
        for dir in &opts.lib_paths {
            let src = Path::new(dir).join(&dll_name);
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
                if let Err(e) = fs::copy(&src, &dst) {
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
