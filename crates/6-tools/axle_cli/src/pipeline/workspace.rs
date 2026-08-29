//! Workspace builds — many crates, one artefact.
//!
//! Pipeline role: the multi-crate counterpart of the single-source path in
//! [`super`]. Entry: one [`axle_project::CrateSource`] per member plus the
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
use axle_lexer::tokenize_with_source;
use axle_sema::AnalyzeOptions;
use std::path::PathBuf;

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
    sources: &[axle_project::CrateSource],
    root: axle_hir::CrateId,
    output: &str,
    emit: EmitKind,
    opts: &PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(opts);
    let front = front(sources, root)?;
    let index = source_index(sources, &front);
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
    sources: &[axle_project::CrateSource],
    root: axle_hir::CrateId,
    opts: &PipelineOptions,
) -> Result<(), ()> {
    let prof = make_profiler(opts);
    let front = front(sources, root)?;
    let index = source_index(sources, &front);
    analyze(&front, &index, opts, &prof)?;
    render(&prof);
    Ok(())
}

/// What lexing and parsing every crate produced: sema's input, plus what
/// the diagnostics and the link line need afterwards.
struct Front {
    crate_inputs: Vec<axle_sema::CrateInput>,
    /// One pseudo-path per crate, in `sources` order — what a diagnostic
    /// names.
    paths: Vec<String>,
    /// Each crate's `SourceId`, in `sources` order.
    ids: Vec<axle_diagnostics::SourceId>,
    /// Index of the root crate in `sources`.
    root_index: usize,
    /// Libraries the crates' own `extern "C" from "…"` blocks named.
    link_libs: Vec<String>,
}

impl Front {
    /// The root crate's pseudo-path — what a synthesised node frames
    /// against.
    fn root_path(&self) -> &str {
        self.paths[self.root_index].as_str()
    }

    /// The root crate's merged source — the text a span with no file of
    /// its own frames against.
    fn root_source<'a>(&self, sources: &'a [axle_project::CrateSource]) -> &'a str {
        sources[self.root_index].source.as_str()
    }

    /// The root crate's parsed tree — what `--emit=ast` prints.
    fn root_program(&self) -> &axle_ast::Program {
        &self.crate_inputs[self.root_index].program
    }
}

/// Lex and parse every crate into sema's input.
fn front(sources: &[axle_project::CrateSource], root: axle_hir::CrateId) -> Result<Front, ()> {
    let mut crate_inputs = Vec::with_capacity(sources.len());
    let mut source_map = SourceMap::new();
    let mut crate_ids = Vec::with_capacity(sources.len());
    let mut paths = Vec::with_capacity(sources.len());
    let mut root_index = 0usize;
    let mut link_libs: Vec<String> = Vec::new();
    for (i, cs) in sources.iter().enumerate() {
        let pseudo = format!("{}/src", cs.name);
        let sid = source_map.add_file(PathBuf::from(&pseudo), cs.source.clone());
        let tokens = match tokenize_with_source(&cs.source, sid) {
            Ok(t) => t,
            Err(es) => {
                errors::print_lex_errors(&pseudo, &cs.source, &es);
                return Err(());
            }
        };
        let program = match axle_parser::parse(tokens) {
            Ok(p) => p,
            Err(es) => {
                errors::print_parse_errors(&pseudo, &cs.source, &es);
                return Err(());
            }
        };
        if cs.id == root {
            root_index = i;
        }
        crate_ids.push(sid);
        paths.push(pseudo);
        // A crate that says where its symbols come from — `extern "C" from
        // "gdi32" { … }` — has answered the link line's question, and the
        // answer is the *crate's*, not the root's. Collected here, from
        // every member, because the artefact is one binary and the linker
        // is asked once: a dependency's block would otherwise resolve at
        // compile time and go missing at link time, which is the one place
        // the author cannot see it was ever said.
        link_libs.extend(program.link_libs.iter().cloned());
        crate_inputs.push(axle_sema::CrateInput {
            id: cs.id,
            name: cs.name.clone(),
            deps: cs.deps.clone(),
            is_root: cs.id == root,
            program,
        });
    }
    Ok(Front {
        crate_inputs,
        paths,
        ids: crate_ids,
        root_index,
        link_libs,
    })
}

/// Every crate registered against its own text, so a diagnostic raised
/// in a dependency frames against that dependency's source rather than
/// indexing one crate's byte offsets into another's. Synthesised nodes
/// carry `SourceId::ANONYMOUS` and frame against the root crate.
fn source_index<'a>(
    sources: &'a [axle_project::CrateSource],
    front: &'a Front,
) -> errors::SourceIndex<'a> {
    let mut index =
        errors::SourceIndex::with_fallback(front.root_path(), front.root_source(sources));
    for (i, cs) in sources.iter().enumerate() {
        index.push(front.ids[i], front.paths[i].as_str(), cs.source.as_str());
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
