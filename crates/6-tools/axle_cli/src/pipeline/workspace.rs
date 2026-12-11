//! Workspace builds — many crates, one artefact.
//!
//! Pipeline role: the multi-crate counterpart of the single-source path in
//! [`super`]. Entry: one [`axle_project::unit::CrateUnit`] per member plus the
//! root crate's id. Exit: the same artefact `--emit` names, produced from
//! one `HirProgram` the crates were lowered into together.
//!
//! A module of its own because the workspace and single-source pipelines differ
//! in exactly one thing — how the HIR is produced — and everything after that
//! point is [`super::emit::emit_hir`], shared by both.
//!
//! [`check_workspace`] stops where the HIR is produced: `axle check` asks
//! the front end's question and nothing after it, and asks it of the same
//! function a build does, so a project that checks green is a project
//! whose sema a build has already agreed with.

use axle_diagnostics::SourceMap;

use axle_sema::{AnalyzeOptions, OptionalPasses, UnreachedBodies};

use super::front::{parse_unit, source_index, FileFrame};
use super::{emit, errors, make_profiler, render, stdlib_metadata, EmitKind, PipelineOptions};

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
    units: &[axle_project::unit::CrateUnit],
    root: axle_hir_core::ids::CrateId,
    output: &str,
    emit: EmitKind,
    opts: &PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(opts);
    let mut front = front(units, root, &prof)?;
    let Some(entry) = front.frames.get(front.root_frame) else {
        return Err(());
    };
    let index = source_index(&front.frames, entry);
    // The journal is filled by the analysis, and only while a recorder is live,
    // so the bracket spans `analyze` rather than the emission that reads the log
    // — the same shape the single-source path takes.
    let recorder = match emit.reads_the_journal() {
        true => axle_sema_decisions::recorder(),
        false => None,
    };
    let analysed = analyze(
        &front.crate_inputs,
        &index,
        opts,
        &prof,
        emit.unreached_bodies(),
    );
    let journal = recorder.map(|r| r.take()).unwrap_or_default();
    let hir = analysed?;
    if !emit.prints_the_parsed_tree() {
        front.crate_inputs.iter_mut().for_each(release_parsed_tree);
    }

    // Appended to whatever the manifests and `--link-lib` already asked
    // for; `spend_program_link_libs` de-duplicates, so a library named in both
    // places reaches the linker once. Sema's list already spans every crate.
    let mut opts = opts.clone();
    opts.spend_program_link_libs(&hir);

    let outcome = emit::emit_hir(emit::EmitRequest {
        hir: &hir,
        sources: &index,
        program: &front.crate_inputs[front.root_index].program,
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
    units: &[axle_project::unit::CrateUnit],
    root: axle_hir_core::ids::CrateId,
    opts: &PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(opts);
    let front = front(units, root, &prof)?;
    let Some(entry) = front.root_frame() else {
        return Err(());
    };
    let index = source_index(&front.frames, entry);
    analyze(
        &front.crate_inputs,
        &index,
        opts,
        &prof,
        UnreachedBodies::Kept,
    )?;
    render(&prof);
    Ok(())
}

/// [`check_workspace`] followed by a verified lowering of the whole program:
/// `axle check --deep` on a project of several crates.
///
/// # Errors
/// `Err(())` if a phase fails or codegen refuses the program — diagnostics are
/// printed to stderr first.
#[allow(clippy::result_unit_err)]
pub fn deep_check_workspace(
    units: &[axle_project::unit::CrateUnit],
    root: axle_hir_core::ids::CrateId,
    opts: &PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(opts);
    let front = front(units, root, &prof)?;
    let Some(entry) = front.root_frame() else {
        return Err(());
    };
    let index = source_index(&front.frames, entry);
    let hir = analyze(
        &front.crate_inputs,
        &index,
        opts,
        &prof,
        UnreachedBodies::Kept,
    )?;
    let lowered = super::lower_and_verify(&hir, &entry.path, opts);
    render(&prof);
    lowered.map_err(|codegen_errors| errors::print_codegen_errors(&index, &codegen_errors))
}

/// What lexing and parsing every crate produced: sema's input, plus what
/// the diagnostics and the link line need afterwards.
struct Front {
    crate_inputs: Vec<axle_sema::CrateInput>,
    /// One frame per **file**, across every crate, in walk order.
    frames: Vec<FileFrame>,
    /// Index of the root crate in `crate_inputs`.
    root_index: usize,
    /// Index into `frames` of the root crate's **entry** — the last file
    /// of its post-order walk, which is what a synthesised node frames
    /// against and what names the LLVM module.
    root_frame: usize,
}

impl Front {
    /// The root crate's entry file.
    fn root_frame(&self) -> Option<&FileFrame> {
        self.frames.get(self.root_frame)
    }
}

/// Drop a crate's parsed declarations once the analysis has read them. The
/// tree is most of what the front end allocated, and holding it through
/// emission puts it under codegen's peak for nothing.
fn release_parsed_tree(input: &mut axle_sema::CrateInput) {
    input.program.declarations = Vec::new();
}

/// Lex and parse every crate into sema's input.
///
/// One `SourceMap` for the whole workspace, so file *k* of crate *j* gets
/// an id no other file shares — a fresh map per crate would hand every
/// crate `SourceId(0)` and make two crates' spans indistinguishable.
fn front(
    units: &[axle_project::unit::CrateUnit],
    root: axle_hir_core::ids::CrateId,
    prof: &axle_common::Profiler,
) -> Result<Front, ()> {
    let mut source_map = SourceMap::new();
    let mut crate_inputs = Vec::with_capacity(units.len());
    let mut frames: Vec<FileFrame> = Vec::new();
    let mut root_index = 0usize;
    let mut root_frame = 0usize;

    for (i, cu) in units.iter().enumerate() {
        let (program, mut crate_frames) = parse_unit(&cu.files, &mut source_map, prof)?;
        frames.append(&mut crate_frames);
        if cu.id == root {
            root_index = i;
            // After the append, so this is the crate's *entry* rather
            // than its first dependency module.
            root_frame = frames.len().saturating_sub(1);
        }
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
    })
}

/// Lower every crate into one `HirProgram`, printing sema's diagnostics
/// against `index` on failure.
fn analyze(
    crates: &[axle_sema::CrateInput],
    index: &errors::SourceIndex<'_>,
    opts: &PipelineOptions,
    prof: &axle_common::Profiler,
    unreached: UnreachedBodies,
) -> Result<axle_hir::program::HirProgram, ()> {
    let mut analyze_opts = AnalyzeOptions::with_stdlib(stdlib_metadata())
        .with_profiler(prof)
        .with_optional_passes(OptionalPasses::from_transforms_enabled(
            opts.opt_level.enables_hir_transforms(),
        ))
        .with_unreached_bodies(unreached);
    analyze_opts.simd_capabilities = opts.simd_capabilities();
    // Every crate's `@target` declarations are selected by the build's
    // target, the same one that selected each crate's port.
    analyze_opts.target = Some(opts.target_facts());
    match prof.time("sema", 0, || {
        axle_sema::analyze_workspace(crates, analyze_opts)
    }) {
        Ok(hir) => Ok(hir),
        Err(es) => {
            errors::print_semantic_errors(index, &es);
            Err(())
        }
    }
}
