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

use crate::errors;

/// One file's identity, for framing a diagnostic against its own text.
pub(super) struct FileFrame {
    pub id: SourceId,
    pub path: String,
    pub original: String,
}

/// Register, lex and parse every file of `files` into one `Program`.
pub(super) fn parse_unit(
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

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
