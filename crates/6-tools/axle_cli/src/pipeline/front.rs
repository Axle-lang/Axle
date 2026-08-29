//! Lexing and parsing a unit of files into one `Program`.
//!
//! Each file is registered in the shared [`SourceMap`] under its **own**
//! [`SourceId`] and lexed from its `sema_source`, whose byte length
//! matches the text on disk — so every span addresses the file its author
//! wrote, and a diagnostic names that file and counts its lines from it.
//!
//! The two loops are all-or-nothing on purpose. The concatenated form
//! this replaces went through `axle_parser::parse`, which reports **every**
//! error in the unit before failing; stopping at the first file would
//! report fewer diagnostics for the same broken project. So: lex every
//! file, print every lex failure, stop — then parse every file, print
//! every parse failure, stop.
//!
//! Entry: a dependency-first unit. Exit: one `Program` whose declarations
//! are the files' in that order, plus one frame per file for diagnostic
//! framing.

use axle_ast::Program;
use axle_common::Profiler;
use axle_diagnostics::{SourceId, SourceMap, Span};
use axle_lexer::{tokenize_with_source, SpannedToken};
use axle_project::UnitFile;

use std::path::PathBuf;

use axle_common::target::TargetFacts;
use axle_hir::HirProgram;

use super::{stdlib_metadata, AnalyzeOptions, OptLevel};
use crate::errors;

/// One file's identity, for framing a diagnostic against its own text.
pub(crate) struct FileFrame {
    pub id: SourceId,
    pub path: String,
    pub original: String,
}

/// Register, lex and parse every file of `files` into one `Program`.
pub(crate) fn parse_unit(
    files: &[UnitFile],
    map: &mut SourceMap,
    prof: &Profiler,
) -> Result<(Program, Vec<FileFrame>), ()> {
    let frames: Vec<FileFrame> = files
        .iter()
        .map(|f| FileFrame {
            id: map.add_file(f.path.clone(), f.original.clone()),
            path: crate::project::readable(&f.path),
            original: f.original.clone(),
        })
        .collect();

    let mut streams: Vec<Vec<SpannedToken>> = Vec::with_capacity(files.len());
    let mut lex_failed = false;
    for (f, frame) in files.iter().zip(&frames) {
        match prof.time("lex", 0, || tokenize_with_source(&f.sema_source, frame.id)) {
            Ok(tokens) => streams.push(tokens),
            Err(es) => {
                errors::print_lex_errors(&frame.path, &frame.original, &es);
                lex_failed = true;
            }
        }
    }
    if lex_failed {
        return Err(());
    }

    let mut declarations = Vec::new();
    let mut link_libs: Vec<String> = Vec::new();
    let mut parse_failed = false;
    for (tokens, frame) in streams.into_iter().zip(&frames) {
        let (mut program, es) = prof.time("parse", 0, || axle_parser::parse_recovering(tokens));
        if !es.is_empty() {
            errors::print_parse_errors(&frame.path, &frame.original, &es);
            parse_failed = true;
            continue;
        }
        declarations.append(&mut program.declarations);
        link_libs.extend(program.link_libs);
    }
    if parse_failed {
        return Err(());
    }

    let span = frames
        .first()
        .map(|f| Span::with_source(f.id, 0, 0))
        .unwrap_or_else(|| Span::new(0, 0));
    Ok((
        Program::with_link_libs(declarations, span, link_libs),
        frames,
    ))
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
pub(crate) fn run_analysis_pipeline(
    source: &str,
    path: &str,
    opt: OptLevel,
    facts: &TargetFacts,
    prof: &axle_common::Profiler,
) -> Result<(Program, HirProgram), ()> {
    run_analysis_pipeline_with_entry(source, path, opt, facts, prof, true)
}

/// The same pipeline, told whether an entry point is required.
///
/// `require_entry` is false for the artefact that *is* a library: an
/// object file. Demanding `main` there would be demanding an entry point
/// of something whose whole purpose is to be linked into someone else's —
/// and the refusal arrives with a hint ("add `fn main()`") that is wrong
/// for what the author asked for.
pub(crate) fn run_analysis_pipeline_with_entry(
    source: &str,
    path: &str,
    opt: OptLevel,
    facts: &TargetFacts,
    prof: &axle_common::Profiler,
    require_entry: bool,
) -> Result<(Program, HirProgram), ()> {
    let one = [axle_project::UnitFile {
        path: PathBuf::from(path),
        original: source.to_string(),
        sema_source: source.to_string(),
    }];
    run_analysis_pipeline_unit(&one, opt, facts, prof, require_entry)
}

/// The analysis pipeline over a whole unit: every file lexed and parsed
/// under its own `SourceId`, then one sema run over the appended
/// declarations.
pub(crate) fn run_analysis_pipeline_unit(
    files: &[axle_project::UnitFile],
    opt: OptLevel,
    facts: &TargetFacts,
    prof: &axle_common::Profiler,
    require_entry: bool,
) -> Result<(Program, HirProgram), ()> {
    analyse_unit(files, opt, facts, prof, require_entry).map(|(p, h, _)| (p, h))
}

/// The same, handing back the per-file frames so a caller that renders
/// its own diagnostics — codegen's — can frame them against the file each
/// span belongs to.
pub(crate) fn analyse_unit(
    files: &[axle_project::UnitFile],
    opt: OptLevel,
    facts: &TargetFacts,
    prof: &axle_common::Profiler,
    require_entry: bool,
) -> Result<(Program, HirProgram, Vec<FileFrame>), ()> {
    let mut source_map = SourceMap::new();
    let (program, frames) = parse_unit(files, &mut source_map, prof)?;

    // Pass 3: Semantic analysis. Sema consumes the deserialised
    // stdlib metadata so user code sees real stdlib signatures;
    // `stdlib_metadata()` panics if the embedded blob is
    // unreadable rather than silently degrading to an inline shim.
    // The profiler is threaded in so each sema pass / analysis reports
    // its own time + RSS (depth 1/2 under the `sema` total below).
    // The level reaches sema here and nowhere else: `enables_hir_transforms`
    // is what makes `-O0` one fewer HIR rewrite rather than only a smaller
    // LLVM pipeline.
    let mut analyze_opts = AnalyzeOptions::with_stdlib(stdlib_metadata())
        .with_profiler(prof)
        .with_optional_passes(opt.enables_hir_transforms());
    // Detect host SIMD capabilities so sema can reject
    // `@vectorize(width: N)` requests the target can't satisfy
    // (E0292). Cross-compilation via `--target` already routes
    // through codegen's TargetMachine; the per-triple feature
    // detection lands when the explicit-target path needs it.
    analyze_opts.simd_capabilities = Some(axle_codegen::host_simd_capabilities());
    // The same facts that pick a port's files pick a declaration's
    // `@target`: one target, one program, whichever granularity the
    // author wrote the condition at.
    analyze_opts.target = Some(facts.clone());
    analyze_opts = analyze_opts.with_require_main(require_entry);
    let sema_result = prof.time("sema", 0, || {
        axle_sema::analyze_with_opts(&program, analyze_opts)
    });
    let hir = match sema_result {
        Ok(hir) => hir,
        Err(sema_errors) => {
            let (path, text): (&str, &str) = frames
                .first()
                .map(|f| (f.path.as_str(), f.original.as_str()))
                .unwrap_or(("", ""));
            let mut index = errors::SourceIndex::with_fallback(path, text);
            for f in &frames {
                index.push(f.id, &f.path, &f.original);
            }
            errors::print_semantic_errors(&index, &sema_errors);
            return Err(());
        }
    };

    Ok((program, hir, frames))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, text: &str) -> UnitFile {
        UnitFile {
            path: PathBuf::from(path),
            original: text.to_string(),
            sema_source: text.to_string(),
        }
    }

    /// The property the whole per-file model exists for: a declaration
    /// carries the id of the file that declared it, so a diagnostic can
    /// name that file and a later pass can ask which module it belongs
    /// to. The merged form gave every declaration one id per crate.
    #[test]
    fn test_parse_unit_stamps_each_declaration_with_its_own_file() {
        let files = [
            file("a.axle", "fn a() : i32 { return 1; }\n"),
            file("b.axle", "fn b() : i32 { return 2; }\n"),
        ];
        let mut map = SourceMap::new();
        let (program, frames) =
            parse_unit(&files, &mut map, &Profiler::disabled()).expect("both files parse");

        assert_ne!(frames[0].id, frames[1].id, "two files, two ids");
        assert_eq!(
            program
                .declarations
                .iter()
                .map(|d| d.span.source())
                .collect::<Vec<_>>(),
            vec![frames[0].id, frames[1].id],
            "each declaration points at the file it came from"
        );
    }

    /// A unit of one file is what a single-file compilation is, and it
    /// must stay indistinguishable from what the pipeline did before.
    #[test]
    fn test_parse_unit_of_one_file_uses_one_id() {
        let files = [file("only.axle", "fn a() : i32 { return 1; }\n")];
        let mut map = SourceMap::new();
        let (program, frames) =
            parse_unit(&files, &mut map, &Profiler::disabled()).expect("parses");
        assert_eq!(frames.len(), 1);
        assert_eq!(program.declarations.len(), 1);
        assert_eq!(program.declarations[0].span.source(), frames[0].id);
    }
}
