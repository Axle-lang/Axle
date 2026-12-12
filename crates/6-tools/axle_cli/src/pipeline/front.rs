//! Lexing and parsing a unit of files into one `Program`.
//!
//! Each file is registered in the shared [`SourceMap`] under its **own**
//! [`SourceId`] and lexed from its `sema_source`, whose byte length
//! matches the text on disk — so every span addresses the file its author
//! wrote, and a diagnostic names that file and counts its lines from it.
//!
//! Each phase is all-or-nothing across the whole unit. The concatenated
//! form this replaces went through `axle_parser::parse`, which reports
//! **every** error before failing; stopping at the first file would report
//! fewer diagnostics for the same broken project.
//!
//! Entry: a dependency-first unit — the entry file **last**, since the
//! import walk is post-order. Exit: one `Program` whose declarations are
//! the files' in that order, plus one frame per file.

use std::path::PathBuf;

use axle_common::target::TargetFacts;
use axle_common::{Profiler, SimdCapabilities};
use axle_diagnostics::{SourceId, SourceMap, Span};

use axle_ast::declaration::Declaration;
use axle_ast::program::Program;
use axle_hir::program::HirProgram;

use axle_lexer::{tokenize_with_source, SpannedToken};
use axle_project::unit::UnitFile;
use axle_sema::{EntryPoint, OptionalPasses, UnreachedBodies};

use super::{stdlib_metadata, AnalyzeOptions, OptLevel};
use crate::{errors, project};

/// One file's identity, for framing a diagnostic against its own text.
pub(crate) struct FileFrame {
    pub id: SourceId,
    pub path: String,
    pub original: String,
}

/// The unit's entry — the **last** frame, because the import walk is
/// post-order and pushes a module before the file that imported it.
///
/// It is the file the author named, so it is what names the LLVM module
/// and what a span carrying no file of its own frames against. `None`
/// only for an empty unit, which no resolver produces.
pub(crate) fn entry_frame(frames: &[FileFrame]) -> Option<&FileFrame> {
    frames.last()
}

/// Every file registered against its own text, so a diagnostic resolves
/// to the module that raised it. `fallback` frames a span carrying no
/// file — the nodes sema synthesises, which hold `SourceId::ANONYMOUS`.
pub(crate) fn source_index<'a>(
    frames: &'a [FileFrame],
    fallback: &'a FileFrame,
) -> errors::SourceIndex<'a> {
    let mut index = errors::SourceIndex::with_fallback(&fallback.path, &fallback.original);
    for f in frames {
        index.push(f.id, &f.path, &f.original);
    }
    index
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
            // The readable form, so a report reads the way `axle ports`
            // and every refusal already do. The map keeps the real path.
            path: project::readable(&f.path),
            original: f.original.clone(),
        })
        .collect();

    let streams = prof.time("lex", 0, || lex_all(files, &frames))?;
    let declarations = prof.time("parse", 0, || parse_all(streams, &frames))?;

    let span = entry_frame(&frames)
        .map(|f| Span::with_source(f.id, 0, 0))
        .unwrap_or_else(|| Span::new(0, 0));
    Ok((Program::new(declarations, span), frames))
}

/// One token stream per file, or nothing — every failure is printed
/// against the file that produced it before the phase gives up.
///
/// Returning `Err` rather than a short vector is what keeps the streams
/// and the frames the same length for the phase that pairs them.
fn lex_all(files: &[UnitFile], frames: &[FileFrame]) -> Result<Vec<Vec<SpannedToken>>, ()> {
    let mut streams = Vec::with_capacity(files.len());
    let mut failed = false;
    for (f, frame) in files.iter().zip(frames) {
        match tokenize_with_source(&f.sema_source, frame.id) {
            Ok(tokens) => streams.push(tokens),
            Err(errs) => {
                errors::print_lex_errors(&frame.path, &frame.original, &errs);
                failed = true;
            }
        }
    }
    if failed {
        return Err(());
    }
    Ok(streams)
}

/// Every file's declarations appended in walk order.
fn parse_all(
    streams: Vec<Vec<SpannedToken>>,
    frames: &[FileFrame],
) -> Result<Vec<Declaration>, ()> {
    let mut declarations = Vec::new();
    let mut failed = false;
    for (tokens, frame) in streams.into_iter().zip(frames) {
        let (mut program, errs) = axle_parser::parse_recovering(tokens);
        if !errs.is_empty() {
            errors::print_parse_errors(&frame.path, &frame.original, &errs);
            failed = true;
            continue;
        }
        declarations.append(&mut program.declarations);
    }
    if failed {
        return Err(());
    }
    Ok(declarations)
}

/// Lex, parse and analyse one source as a unit of its own — the shape a
/// test or a single-file compilation wants, where there is no import
/// closure to resolve.
#[allow(clippy::result_unit_err)]
pub(crate) fn run_analysis_pipeline(
    source: &str,
    path: &str,
    opt: OptLevel,
    facts: &TargetFacts,
    simd: SimdCapabilities,
    prof: &Profiler,
    unreached: UnreachedBodies,
) -> Result<(Program, HirProgram), ()> {
    let one = [UnitFile {
        path: PathBuf::from(path),
        original: source.to_string(),
        sema_source: source.to_string(),
    }];
    analyse_unit(&one, opt, facts, simd, prof, true, unreached).map(|(p, h, _)| (p, h))
}

/// The analysis pipeline over a whole unit, for a caller with no
/// diagnostics of its own to render.
pub(crate) fn run_analysis_pipeline_unit(
    files: &[UnitFile],
    opt: OptLevel,
    facts: &TargetFacts,
    simd: SimdCapabilities,
    prof: &Profiler,
    require_entry: bool,
) -> Result<(Program, HirProgram), ()> {
    analyse_unit(
        files,
        opt,
        facts,
        simd,
        prof,
        require_entry,
        UnreachedBodies::Kept,
    )
    .map(|(p, h, _)| (p, h))
}

/// The same, handing back the per-file frames so a caller that renders
/// its own diagnostics — codegen's — can frame them against the file each
/// span belongs to.
///
/// `require_entry` is false for the artefact that *is* a library: an
/// object file. Demanding `main` there would be demanding an entry point
/// of something whose whole purpose is to be linked into someone else's,
/// and the refusal arrives with a hint ("add `fn main()`") that is wrong
/// for what the author asked for.
pub(crate) fn analyse_unit(
    files: &[UnitFile],
    opt: OptLevel,
    facts: &TargetFacts,
    simd: SimdCapabilities,
    prof: &Profiler,
    require_entry: bool,
    unreached: UnreachedBodies,
) -> Result<(Program, HirProgram, Vec<FileFrame>), ()> {
    let mut source_map = SourceMap::new();
    let (program, frames) = parse_unit(files, &mut source_map, prof)?;

    // Sema consumes the deserialised stdlib metadata so user code sees real
    // stdlib signatures; `stdlib_metadata()` panics on an unreadable blob
    // rather than degrading to an inline shim. The profiler is threaded in so
    // each sema pass reports its own time under the `sema` total, and the
    // level reaches sema here alone — `enables_hir_transforms` is what makes
    // `-O0` one fewer HIR rewrite, not only a smaller LLVM pipeline.
    let mut analyze_opts = AnalyzeOptions::with_stdlib(stdlib_metadata())
        .with_profiler(prof)
        .with_optional_passes(OptionalPasses::from_transforms_enabled(
            opt.enables_hir_transforms(),
        ))
        .with_unreached_bodies(unreached);
    // The cap `@vectorize(width: N)` is validated against, and the lane width
    // `auto_vectorize` plans, are the emitted target's (E0292).
    analyze_opts.simd_capabilities = simd;
    // The same facts that pick a port's files pick a declaration's
    // `@target`: one target, one program, whichever granularity the
    // author wrote the condition at.
    analyze_opts.target = Some(facts.clone());
    let entry_point = if require_entry {
        EntryPoint::Required
    } else {
        EntryPoint::Optional
    };
    analyze_opts = analyze_opts.with_entry_point(entry_point);

    let sema_result = prof.time("sema", 0, || {
        axle_sema::analyze_with_opts(&program, analyze_opts)
    });
    let hir = match sema_result {
        Ok(hir) => hir,
        Err(sema_errors) => {
            if let Some(entry) = entry_frame(&frames) {
                errors::print_semantic_errors(&source_index(&frames, entry), &sema_errors);
            }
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

    /// The entry is the file the author named, and a post-order walk puts
    /// it last. Taking the first frame instead names a sibling module, and
    /// the LLVM module carries that name.
    #[test]
    fn test_entry_frame_is_the_last_file_of_the_walk() {
        let files = [
            file("helper.axle", "fn a() : i32 { return 1; }\n"),
            file("main.axle", "fn main() : i32 { return 0; }\n"),
        ];
        let mut map = SourceMap::new();
        let (_, frames) = parse_unit(&files, &mut map, &Profiler::disabled()).expect("parses");
        assert_eq!(
            entry_frame(&frames).map(|f| f.path.as_str()),
            Some("main.axle")
        );
    }
}
