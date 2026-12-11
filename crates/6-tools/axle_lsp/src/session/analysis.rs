//! Full compilation pipeline condensed to one call.
//!
//! [`analyze_once`] owns the document's [`SourceMap`] — every emitted
//! [`axle_diagnostics::Span`] in the resulting HIR / errors therefore
//! references the same [`SourceId`] the caller gets back, so
//! `source_map.span_to_lsp_range(span)` is well-formed.
//!
//! The pipeline runs start-to-finish on every call — there is no
//! incremental cache — which is fast enough for files under ~1 kLOC.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::{fs, io};

use axle_diagnostics::{SourceId, SourceMap, Span};

use axle_ast::program::Program;
use axle_hir::program::HirProgram;
use axle_hir::query::span_index::SpanIndex;

use axle_lexer::{tokenize_recovering, LexError};
use axle_parser::ParseError;
use axle_project::graph::canon;
use axle_project::model::ProjectModel;
use axle_sema::{AnalyzeOptions, SemanticError};

use super::stdlib;

/// Successful analysis: HIR + span index ready for hover / goto-def.
#[derive(Debug, Clone)]
pub struct Analysis {
    pub hir: HirProgram,
    pub span_index: SpanIndex,
}

/// All stage outputs a handler might care about.
#[derive(Debug, Clone, Default)]
pub struct AnalysisReport {
    pub source_map: SourceMap,
    pub source_id: SourceId,
    pub lex_errors: Vec<LexError>,
    pub parse_errors: Vec<ParseError>,
    pub semantic_errors: Vec<SemanticError>,
    /// Partial HIR + span index for IDE queries: the recovered HIR even when
    /// the file has lex / parse / semantic errors, which travel in the vectors
    /// above independently of this field. Both producers (`analyze_once`,
    /// `analyze_project`) populate it unconditionally, so it is `None` only in
    /// the synthetic no-analysis state a test builds; a document with no
    /// analysis at all carries `Document::report == None`, not a report whose
    /// `analysis` is `None`.
    pub analysis: Option<Analysis>,
}

impl AnalysisReport {
    /// `true` if the report contains no errors at any stage.
    pub fn is_clean(&self) -> bool {
        self.lex_errors.is_empty()
            && self.parse_errors.is_empty()
            && self.semantic_errors.is_empty()
    }
}

/// Run the full pipeline against `source`. The path string is used
/// for the [`SourceMap`] entry so diagnostics carry human-readable
/// filenames (the LSP normally passes the document URI path).
pub fn analyze_once(source: &str, path: &str) -> AnalysisReport {
    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(path), source.to_string());

    // Recovering lex + parse: a syntax error never discards the valid
    // tokens / declarations around it, so the HIR below is built from the
    // partial AST and IDE queries keep working mid-edit. Each stage's
    // errors travel in their own vector for diagnostics.
    let (tokens, lex_errors) = tokenize_recovering(source, source_id);
    let (program, parse_errors) = axle_parser::parse_recovering(tokens);

    let opts = options_for(Some(Path::new(path)));
    // Recovering lowering: keep the (partial) HIR even when the file has
    // semantic errors, so hover / go-to-definition / completion still work
    // mid-edit. Diagnostics are carried separately in `semantic_errors`.
    let (hir, semantic_errors) = axle_sema::analyze_recovering(&program, opts);
    let span_index = SpanIndex::build(&hir);
    AnalysisReport {
        source_map,
        source_id,
        lex_errors,
        parse_errors,
        semantic_errors,
        analysis: Some(Analysis { hir, span_index }),
    }
}

/// The options a document is analysed under — the one place the LSP chooses
/// them, so diagnostics and `@` completion agree. A source of the stdlib tree
/// this server was built from is analysed as the stdlib build compiles it
/// ([`AnalyzeOptions::for_lsp_stdlib`]), or it would be refused what only the
/// stdlib may write (`@wait`, a `__`-prefixed name). Anything else is a program.
pub(crate) fn options_for(path: Option<&Path>) -> AnalyzeOptions<'static> {
    let stdlib = stdlib::stdlib();
    match path {
        Some(path) if is_stdlib_source(path) => AnalyzeOptions::for_lsp_stdlib(stdlib),
        Some(_) | None => AnalyzeOptions::for_lsp(stdlib),
    }
}

/// Whether `path` sits inside `axle_stdlib::STDLIB_SOURCE_DIR`, the crate this
/// server's embedded stdlib was built from — every `.axle` there is a stdlib
/// module.
fn is_stdlib_source(path: &Path) -> bool {
    static STDLIB_ROOT: OnceLock<PathBuf> = OnceLock::new();
    let root = STDLIB_ROOT.get_or_init(|| canon(Path::new(axle_stdlib::STDLIB_SOURCE_DIR)));
    canon(path).starts_with(root)
}

/// Project-aware analysis. Assembles `active`'s whole compilation unit
/// (entry + imported siblings + path dependencies), lexes/parses each
/// file under its own [`SourceId`] into one shared [`SourceMap`], merges
/// the declarations into a single program, and runs sema once — so
/// `use crate::…` resolves and goto/hover work across files. The active
/// file is served from `active_text` (its unsaved buffer); siblings are
/// read from disk.
///
/// Falls back to [`analyze_once`] on the active buffer alone when the
/// unit can't be assembled or doesn't contain the active file, so a
/// broken sibling never blanks the active file's own diagnostics. Lex
/// and parse recover per file, so every file always contributes its
/// recovered declarations and the merged program always reaches sema.
pub fn analyze_project(model: &ProjectModel, active: &Path, active_text: &str) -> AnalysisReport {
    let active_canon = canon(active);
    let read = |p: &Path| -> io::Result<String> {
        if canon(p) == active_canon {
            Ok(active_text.to_string())
        } else {
            fs::read_to_string(p)
        }
    };
    let extra = [active.to_path_buf()];
    let files = match axle_project::unit::compilation_unit(model, &extra, &read) {
        Ok(f) if !f.is_empty() => f,
        _ => return analyze_once(active_text, active.to_string_lossy().as_ref()),
    };

    let mut source_map = SourceMap::new();
    let mut active_id: Option<SourceId> = None;
    let mut lex_errors = Vec::new();
    let mut parse_errors = Vec::new();
    let mut declarations = Vec::new();
    for uf in &files {
        let is_active = canon(&uf.path) == active_canon;
        let sid = source_map.add_file(uf.path.clone(), uf.original.clone());
        if is_active {
            active_id = Some(sid);
        }
        // Recovering lex + parse per file: each file always contributes
        // its recovered declarations and surfaces its own lex / parse
        // errors, so one broken sibling never blanks the whole unit.
        let (tokens, lex_errs) = tokenize_recovering(&uf.sema_source, sid);
        let (mut program, parse_errs) = axle_parser::parse_recovering(tokens);
        lex_errors.extend(lex_errs);
        parse_errors.extend(parse_errs);
        declarations.append(&mut program.declarations);
    }

    // No active id (the active buffer wasn't part of the assembled unit) →
    // give single-file diagnostics rather than sema noise from a partial
    // unit that doesn't even contain the file being edited.
    let Some(source_id) = active_id else {
        return analyze_once(active_text, active.to_string_lossy().as_ref());
    };

    // The merged program spans several files, so it has no single source
    // range; sema reads per-declaration spans, never `Program.span`.
    let program = Program::new(declarations, Span::new(0, 0));
    let opts = options_for(Some(active));
    // Recovering lowering — see `analyze_once`: keep the HIR even on
    // semantic errors so IDE queries work across the whole compilation unit
    // while it's mid-edit.
    let (hir, semantic_errors) = axle_sema::analyze_recovering(&program, opts);
    let span_index = SpanIndex::build(&hir);
    AnalysisReport {
        source_map,
        source_id,
        lex_errors,
        parse_errors,
        semantic_errors,
        analysis: Some(Analysis { hir, span_index }),
    }
}

#[cfg(test)]
mod tests {
    use axle_sema::ErrorCode;

    use super::*;

    /// A stdlib source declaring `@wait(parks)` natives, in the tree this
    /// server was built from.
    fn stdlib_source() -> PathBuf {
        Path::new(axle_stdlib::STDLIB_SOURCE_DIR)
            .join("axle")
            .join("net")
            .join("dns.axle")
    }

    fn refuses_wait(report: &AnalysisReport) -> bool {
        report
            .semantic_errors
            .iter()
            .any(|e| e.code == ErrorCode::E0011 && e.message.contains("`@wait`"))
    }

    #[test]
    fn test_analyze_once_stdlib_source_accepts_wait() {
        let path = stdlib_source();
        let text = fs::read_to_string(&path).expect("the stdlib tree this server was built from");
        let report = analyze_once(&text, path.to_string_lossy().as_ref());
        assert!(!refuses_wait(&report), "{:?}", report.semantic_errors);
    }

    #[test]
    fn test_analyze_once_program_refuses_wait() {
        let report = analyze_once("@wait(parks)\nextern \"C\" fn recv() : i32;\n", "main.axle");
        assert!(refuses_wait(&report), "{:?}", report.semantic_errors);
    }
}
