//! Workspace builds — many crates, one artefact.
//!
//! Pipeline role: the multi-crate counterpart of the single-source path in
//! [`super`]. Entry: one [`axle_project::CrateUnit`] per member plus the
//! root crate's id. Exit: the same artefact `--emit` names, produced from
//! one `HirProgram` the crates were lowered into together.
//!
//! Split from the single-source pipeline because the two differ in
//! exactly one thing — how the HIR is produced — and everything after
//! that point is [`super::emit::emit_hir`], shared by both.
//!
//! [`check_workspace`] stops where the HIR is produced: `axle check` asks
//! the front end's question and nothing after it, and asks it of the same
//! function a build does, so a project that checks green is a project
//! whose sema a build has already agreed with.

use super::{errors, make_profiler, render, stdlib_metadata, EmitKind, PipelineOptions};
use axle_diagnostics::SourceMap;
use axle_sema::AnalyzeOptions;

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
    units: &[axle_project::CrateUnit],
    root: axle_hir::CrateId,
    output: &str,
    emit: EmitKind,
    opts: &PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(opts);
    let front = front(units, root, &prof)?;
    let index = source_index(&front);
    let hir = analyze(&front, &index, opts, &prof)?;

    // Appended to whatever the manifests and `--link-lib` already asked
    // for; `link_flags` de-duplicates, so a library named in both places
    // reaches the linker once.
    let mut opts = opts.clone();
    opts.link_libs.extend(front.link_libs.iter().cloned());

    let outcome = super::emit::emit_hir(
        &hir,
        &index,
        front.root_program(),
        front.root_path(),
        output,
        emit,
        &opts,
        &prof,
    );
    render(&prof);
    outcome
}

/// Run a resolved workspace through lex / parse / sema and stop.
///
/// `axle check`'s multi-crate path. It shares [`front`] and [`analyze`]
/// with the build above rather than re-deriving them: a check that ran a
/// different front end from the build's would be a check that can pass
/// on a program the build rejects.
///
/// # Errors
/// `Err(())` if any crate fails to lex / parse / analyse — diagnostics
/// are printed to stderr first.
#[allow(clippy::result_unit_err)]
pub fn check_workspace(
    units: &[axle_project::CrateUnit],
    root: axle_hir::CrateId,
    opts: &PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(opts);
    let front = front(units, root, &prof)?;
    let index = source_index(&front);
    analyze(&front, &index, opts, &prof)?;
    render(&prof);
    Ok(())
}

/// What lexing and parsing every crate produced: sema's input, plus what
/// the diagnostics and the link line need afterwards.
struct Front {
    crate_inputs: Vec<axle_sema::CrateInput>,
    /// One frame per **file**, across every crate, in walk order.
    frames: Vec<super::front::FileFrame>,
    /// Index of the root crate in `crate_inputs`.
    root_index: usize,
    /// Index into `frames` of the root crate's first file — what a
    /// synthesised node, carrying no file of its own, frames against.
    root_frame: usize,
    /// Libraries the crates' own `extern "C" from "…"` blocks named.
    link_libs: Vec<String>,
}

impl Front {
    /// The root crate's entry file — the LLVM module name, and what a
    /// synthesised node frames against.
    fn root_path(&self) -> &str {
        self.frames
            .get(self.root_frame)
            .map(|f| f.path.as_str())
            .unwrap_or("")
    }

    /// That file's text.
    fn root_source(&self) -> &str {
        self.frames
            .get(self.root_frame)
            .map(|f| f.original.as_str())
            .unwrap_or("")
    }

    /// The root crate's parsed tree — what `--emit=ast` prints.
    fn root_program(&self) -> &axle_ast::Program {
        &self.crate_inputs[self.root_index].program
    }
}

/// Lex and parse every crate into sema's input.
///
/// One `SourceMap` for the whole workspace, so file *k* of crate *j* gets
/// an id no other file shares — a fresh map per crate would hand every
/// crate `SourceId(0)` and make two crates' spans indistinguishable.
fn front(
    units: &[axle_project::CrateUnit],
    root: axle_hir::CrateId,
    prof: &axle_common::Profiler,
) -> Result<Front, ()> {
    let mut source_map = SourceMap::new();
    let mut crate_inputs = Vec::with_capacity(units.len());
    let mut frames: Vec<super::front::FileFrame> = Vec::new();
    let mut root_index = 0usize;
    let mut root_frame = 0usize;
    let mut link_libs: Vec<String> = Vec::new();

    for (i, cu) in units.iter().enumerate() {
        let (program, mut crate_frames) =
            super::front::parse_unit(&cu.files, &mut source_map, prof)?;
        if cu.id == root {
            root_index = i;
            root_frame = frames.len();
        }
        // A crate that says where its symbols come from — `extern "C" from
        // "gdi32" { … }` — has answered the link line's question, and the
        // answer is the *crate's*, not the root's. Collected from every
        // member, because the artefact is one binary and the linker is
        // asked once: a dependency's block would otherwise resolve at
        // compile time and go missing at link time.
        link_libs.extend(program.link_libs.iter().cloned());
        frames.append(&mut crate_frames);
        crate_inputs.push(axle_sema::CrateInput {
            id: cu.id,
            name: cu.name.clone(),
            deps: cu.deps.clone(),
            is_root: cu.id == root,
            program,
        });
    }
    Ok(Front {
        crate_inputs,
        frames,
        root_index,
        root_frame,
        link_libs,
    })
}

/// Every **file** registered against its own text, so a diagnostic
/// raised in a dependency's third module frames against that module and
/// counts its lines from it. Synthesised nodes carry
/// `SourceId::ANONYMOUS` and frame against the root crate's entry.
fn source_index<'a>(front: &'a Front) -> errors::SourceIndex<'a> {
    let mut index = errors::SourceIndex::with_fallback(front.root_path(), front.root_source());
    for f in &front.frames {
        index.push(f.id, &f.path, &f.original);
    }
    index
}

/// Lower every crate into one `HirProgram`, printing sema's diagnostics
/// against `index` on failure.
fn analyze(
    front: &Front,
    index: &errors::SourceIndex<'_>,
    opts: &PipelineOptions,
    prof: &axle_common::Profiler,
) -> Result<axle_hir::HirProgram, ()> {
    let mut analyze_opts = AnalyzeOptions::with_stdlib(stdlib_metadata())
        .with_profiler(prof)
        .with_optional_passes(opts.opt_level.enables_hir_transforms());
    analyze_opts.simd_capabilities = Some(axle_codegen::host_simd_capabilities());
    // Every crate's `@target` declarations are selected by the build's
    // target, the same one that selected each crate's port.
    analyze_opts.target = Some(opts.target_facts());
    match prof.time("sema", 0, || {
        axle_sema::analyze_workspace(&front.crate_inputs, analyze_opts)
    }) {
        Ok(hir) => Ok(hir),
        Err(es) => {
            errors::print_semantic_errors(index, &es);
            Err(())
        }
    }
}
