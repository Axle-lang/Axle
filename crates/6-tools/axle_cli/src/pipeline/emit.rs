//! Artefact emission: `compile_to_binary`, `compile_emit_with_opts` and the
//! `emit_hir` router that writes whichever `EmitKind` was asked for from an
//! analysed program.

use std::fs;
use std::path::{Path, PathBuf};

use axle_hir::pretty;

use axle_sema::UnreachedBodies;
use axle_sema_decisions::Decision;

use axle_codegen::FinalArtifact;

use super::checks;
use super::decisions;
use super::front::{self, run_analysis_pipeline};
use super::{header, make_compiler, make_profiler, render, PipelineOptions};
use crate::{errors, profile_map};

/// `--verbose` label for the whole HIR → binary phase (its sub-phases
/// are labelled inside `Compiler::compile_hir_to_binary`).
const CODEGEN: &str = "codegen";

/// Hand a codegen artefact to `consume`, or render the typed codegen errors
/// through the standard diagnostic path. Every `--emit=…` arm that runs codegen
/// funnels through here so the Ok/Err shape lives once.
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

/// Write an artefact to `output`; an I/O failure becomes an `error:` line and
/// `Err(())`.
fn write_artifact(output: &str, bytes: impl AsRef<[u8]>) -> Result<(), ()> {
    fs::write(output, bytes).map_err(|e| {
        eprintln!("error: failed to write {}: {}", output, e);
    })
}

/// What artefact `axle build --emit=…` should produce.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EmitKind {
    /// A linked executable: the ordinary build.
    #[default]
    Binary,
    /// Textual LLVM IR after the level's pass pipeline.
    Llvm,
    /// Textual LLVM IR **as codegen emits it**, before the LLVM pass pipeline
    /// runs. `Llvm` prints the optimised module — even below `-O2`, where the
    /// canonicalisation set still promotes allocas and folds trivial callees —
    /// so this is the one that answers "what did Axle actually produce".
    LlvmRaw,
    /// LLVM bitcode (`.bc`) after the level's pass pipeline.
    Bitcode,
    /// Native assembly text (`.s`).
    Asm,
    /// Native object file (`.o` / `.obj`), pre-link.
    Object,
    /// The pretty-printed HIR after analysis.
    Hir,
    /// The parsed AST as a `{:#?}` debug dump.
    Ast,
    /// A C header (`.h`) declaring this program's `extern "C"` exports,
    /// and the `extern "C"` records their signatures name.
    Header,
    /// The decision journal — what sema concluded and refused, at every
    /// instrumented site. Produced by the analysis itself (`axle_sema_decisions`
    /// records only while a recorder is live), so this arm is the one whose
    /// output is built *during* [`compile_emit_unit`], not from the `HirProgram`
    /// the other arms read.
    Decisions,
    /// The bounds-check inventory — every guard the analysed program still
    /// pays for (indexed accesses, then the guards outside them: a `realloc`
    /// copy, a bulk copy, a loop precheck, a word access), placed in the
    /// source, with the refusals the journal filed for each access. Reads the `HirProgram` *and* the journal, so it opens a recorder
    /// like [`Self::Decisions`].
    Checks,
}

impl EmitKind {
    /// `true` for the one artefact printed from the parsed tree. Every other
    /// is produced from the analysed program, so the tree can be released as
    /// soon as the analysis is over: it is most of what the front end
    /// allocated, and codegen's peak sits on top of whatever is still held.
    pub fn prints_the_parsed_tree(self) -> bool {
        match self {
            EmitKind::Ast => true,
            EmitKind::Binary
            | EmitKind::Llvm
            | EmitKind::LlvmRaw
            | EmitKind::Bitcode
            | EmitKind::Asm
            | EmitKind::Object
            | EmitKind::Hir
            | EmitKind::Header
            | EmitKind::Decisions
            | EmitKind::Checks => false,
        }
    }

    /// Whether this artefact reads the decision journal, so the analysis must
    /// run under a live recorder: `record` files nothing while none is open.
    pub fn reads_the_journal(self) -> bool {
        match self {
            EmitKind::Decisions | EmitKind::Checks => true,
            EmitKind::Binary
            | EmitKind::Llvm
            | EmitKind::LlvmRaw
            | EmitKind::Bitcode
            | EmitKind::Asm
            | EmitKind::Object
            | EmitKind::Hir
            | EmitKind::Ast
            | EmitKind::Header => false,
        }
    }

    /// What sema does with the bodies the entry point cannot reach.
    ///
    /// Only a binary drops them: it would not contain them, and analysing them
    /// is most of the cost of a program built on libraries. Every other
    /// artefact is read by somebody — an IR dump, an object another program
    /// links, a header — and shows each function whether or not `main` calls
    /// it.
    pub fn unreached_bodies(self) -> UnreachedBodies {
        match self {
            EmitKind::Binary => UnreachedBodies::Dropped,
            EmitKind::Llvm
            | EmitKind::LlvmRaw
            | EmitKind::Bitcode
            | EmitKind::Asm
            | EmitKind::Object
            | EmitKind::Hir
            | EmitKind::Ast
            | EmitKind::Header
            | EmitKind::Decisions => UnreachedBodies::Kept,
            // The inventory is of the guards a binary pays for, and a binary
            // holds only what the entry point reaches.
            EmitKind::Checks => UnreachedBodies::Dropped,
        }
    }
}

/// Compile `source` (named `path` in diagnostics) straight to a binary at
/// `output`, with no IR text round-trip.
///
/// `Err(())` means a phase failed and its errors are already on stderr.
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
        EmitKind::Binary.unreached_bodies(),
    )?;
    let mut opts = opts;
    opts.spend_program_link_libs(&hir);

    // Pass 5: Code generation and emit directly to binary
    let output_path = PathBuf::from(output);
    let result = prof.time(CODEGEN, 0, || {
        make_compiler(path, &opts)
            .with_final_exe(FinalArtifact::Executable)
            .compile_hir_to_binary(&hir, &output_path, Some(&prof))
    });
    render(&prof);
    consume_codegen(result, &errors::SourceIndex::single(path, source), |()| {
        Ok(())
    })
}

/// Analyse `source` and write the artefact `emit` names to `output`; the
/// `--emit=…` counterpart of [`compile_to_binary`].
#[allow(clippy::result_unit_err)]
pub fn compile_emit_with_opts(
    source: &str,
    path: &str,
    output: &str,
    emit: EmitKind,
    opts: PipelineOptions,
) -> Result<(), ()> {
    let one = [axle_project::unit::UnitFile {
        path: PathBuf::from(path),
        original: source.to_string(),
        sema_source: source.to_string(),
    }];
    compile_emit_unit(&one, output, emit, opts)
}

/// [`compile_emit_with_opts`] over a resolved unit: each module under its own
/// `SourceId`, so a codegen diagnostic frames against its own file and
/// `--emit=ast` prints the tree the analysis was handed.
#[allow(clippy::result_unit_err)]
pub fn compile_emit_unit(
    files: &[axle_project::unit::UnitFile],
    output: &str,
    emit: EmitKind,
    opts: PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(&opts);
    // An object or header is linked or included by someone else's program,
    // which brings the entry point; requiring one here would refuse the
    // artefact for lacking what its consumer supplies.
    let needs_entry = !matches!(emit, EmitKind::Object | EmitKind::Header);
    // The journal is filled by the analysis while a recorder is live, so the
    // recorder spans `analyse_unit`, not the emission that reads the log. Only
    // this arm opens one; for the others `record` writes nothing.
    let recorder = match emit.reads_the_journal() {
        true => axle_sema_decisions::recorder(),
        false => None,
    };
    let analysed = front::analyse_unit(
        files,
        opts.opt_level,
        &opts.target_facts(),
        opts.simd_capabilities(),
        &prof,
        needs_entry,
        emit.unreached_bodies(),
    );
    let journal = recorder.map(|r| r.take()).unwrap_or_default();
    let (mut program, hir, frames) = analysed?;
    if !emit.prints_the_parsed_tree() {
        program.declarations = Vec::new();
    }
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
/// artefact goes, and the machinery every arm reaches for.
///
/// Named so the two `&str` destinations, `path` (the module name) and `output`
/// (the file), cannot be swapped at a call site. The single-source and the
/// workspace path build the same bundle; only how `hir` is produced differs.
pub(super) struct EmitRequest<'a> {
    /// The analysed HIR every arm lowers or dumps.
    pub hir: &'a axle_hir::program::HirProgram,
    /// Frames a codegen diagnostic (rare; internal errors) against its file.
    pub sources: &'a errors::SourceIndex<'a>,
    /// The parsed tree `--emit=ast` prints.
    pub program: &'a axle_ast::program::Program,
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

/// Emit the artefact `req.emit` names from its already-analysed program;
/// shared by the single-source [`compile_emit_with_opts`] and the workspace
/// [`super::compile_workspace_emit`] paths.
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
                    .with_final_exe(FinalArtifact::Executable)
                    .compile_hir_to_binary(hir, &output_path, Some(prof))
            });
            consume_codegen(result, sources, |()| {
                deploy_link_dlls(opts, &output_path);
                // The profiler's function table, beside the artefact: the one
                // place the compiler's function ids and the `SourceMap`'s file
                // and line are both in hand.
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
            // The trailing nul terminator is trimmed so a strict reader
            // (llvm-dis, `clang -flto`) accepts the file; in-memory blobs keep
            // it for the kernel's own round-trip.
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
        // No codegen: the header spells in C what the program declared, and
        // nothing here consults the target.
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
            // A re-parse could only differ from the tree the analysis was
            // handed.
            write_artifact(output, format!("{program:#?}\n"))
        }
        // A refusal is what a pass concluded, and only the live recorder saw
        // it, so this reads the journal, not the `HirProgram`.
        EmitKind::Decisions => write_artifact(output, decisions::render(decisions)),
        EmitKind::Checks => write_artifact(output, checks::inventory_of(hir, decisions, sources)),
    }
}

/// Copy each linked library's runtime DLL beside the executable, so a
/// `[link]`-dependent binary runs in place: for every `[link]` / `--link-lib`
/// entry, the first `<lib>.dll` in the `--lib-path` directories. A library with
/// no DLL there is fine, since static and system libraries need no sidecar. A
/// failed copy is a warning: the build succeeded and only in-place running is
/// affected.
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
            // Building into the DLL's own directory needs no copy.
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
