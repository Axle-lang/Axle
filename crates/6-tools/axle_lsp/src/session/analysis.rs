//! Full compilation pipeline condensed to one call.
//!
//! [`analyze_once`] owns the document's [`SourceMap`] — every emitted
//! [`axle_diagnostics::Span`] in the resulting HIR / errors therefore
//! references the same [`SourceId`] the caller gets back, so
//! `source_map.span_to_lsp_range(span)` is well-formed.
//!
//! The pipeline runs start-to-finish on every call: there is no incremental
//! cache. What keeps the cost down is that one call covers a whole project and
//! its result is shared, so a report is a handle on the program and never a copy
//! of it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::{fs, io};

use axle_diagnostics::{SourceId, SourceMap, Span};

use axle_ast::declaration::Declaration;
use axle_ast::program::Program;
use axle_hir::program::HirProgram;
use axle_hir::query::span_index::SpanIndex;

use axle_lexer::{tokenize_recovering, LexError};
use axle_parser::ParseError;
use axle_project::graph::canon;
use axle_project::model::ProjectModel;
use axle_project::unit::UnitFile;
use axle_sema::{AnalyzeOptions, SemanticError};

use tower_lsp::lsp_types::Url;

use super::code_tokens::LexedFiles;
use super::stdlib;
use super::unresolved_import::UnresolvedImport;
use crate::hover::waiting::WaitFacts;
use crate::navigation::call_sites::CallSites;
use crate::navigation::declaration_index::DeclarationIndex;
use crate::semantic_tokens::names::KnownNames;

/// Successful analysis: HIR + span index ready for hover / goto-def.
#[derive(Debug)]
pub struct Analysis {
    pub hir: HirProgram,
    pub span_index: SpanIndex,
    lexed: LexedFiles,
    call_sites: OnceLock<CallSites>,
    declarations: OnceLock<DeclarationIndex>,
    wait_facts: OnceLock<Option<WaitFacts>>,
    known_names: OnceLock<KnownNames>,
}

impl Analysis {
    fn of(hir: HirProgram, source_map: &SourceMap) -> Self {
        Self {
            lexed: LexedFiles::of(source_map),
            span_index: SpanIndex::build(&hir),
            hir,
            call_sites: OnceLock::new(),
            declarations: OnceLock::new(),
            wait_facts: OnceLock::new(),
            known_names: OnceLock::new(),
        }
    }

    /// The tokens of each file of the program.
    pub(crate) fn lexed(&self) -> &LexedFiles {
        &self.lexed
    }

    /// Every use of every function and method, walked at the first question and
    /// kept: a client asks once per declaration on screen.
    pub(crate) fn call_sites(&self) -> &CallSites {
        self.call_sites.get_or_init(|| CallSites::of(&self.hir))
    }

    /// What each declaration of the program stands for, filed at the first question.
    pub(crate) fn declarations(&self) -> &DeclarationIndex {
        self.declarations
            .get_or_init(|| DeclarationIndex::of(&self.hir))
    }

    /// Which functions wait, derived at the first hover that asks.
    pub(crate) fn wait_facts(&self) -> Option<&WaitFacts> {
        self.wait_facts
            .get_or_init(|| WaitFacts::of(&self.hir))
            .as_ref()
    }

    /// What the names declared at the top level stand for, read at the first colour
    /// asked.
    pub(crate) fn known_names(&self) -> &KnownNames {
        self.known_names.get_or_init(|| KnownNames::of(&self.hir))
    }
}

/// All stage outputs a handler might care about, read from the point of view of
/// one file. The program and the texts are shared: the reports of two files of one
/// project differ by [`Self::source_id`] alone.
#[derive(Debug, Clone, Default)]
pub struct AnalysisReport {
    pub source_map: Arc<SourceMap>,
    pub source_id: SourceId,
    pub lex_errors: Vec<LexError>,
    pub parse_errors: Vec<ParseError>,
    pub semantic_errors: Vec<SemanticError>,
    /// The imports of this file that lead nowhere, which explain the errors about
    /// the names they should have brought.
    pub unresolved_imports: Vec<UnresolvedImport>,
    /// Partial HIR + span index for IDE queries: the recovered HIR even when
    /// the file has lex / parse / semantic errors, which travel in the vectors
    /// above independently of this field. Both producers (`analyze_once`,
    /// `analyze_project`) populate it unconditionally, so it is `None` only in
    /// the synthetic no-analysis state a test builds; a document with no
    /// analysis at all carries `Document::report == None`, not a report whose
    /// `analysis` is `None`.
    pub analysis: Option<Arc<Analysis>>,
}

impl AnalysisReport {
    /// The report with the imports of the file `path` of `project` followed.
    fn following_imports(mut self, path: &Path, project: &ProjectModel) -> Self {
        let text = self.source_map.file(self.source_id).map(|file| &file.text);
        self.unresolved_imports = text
            .map(|text| UnresolvedImport::all(text, self.source_id, path, project))
            .unwrap_or_default();
        self
    }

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
    let mut front = FrontEnd::default();
    let source_id = front.read(PathBuf::from(path), source, source);
    front.into_report(source_id, Path::new(path))
}

/// The files of a program, lexed and parsed one after the other.
///
/// Every stage recovers: an error keeps what is valid around it and travels in its
/// own list, so a program half typed still has an HIR to answer questions from.
#[derive(Default)]
struct FrontEnd {
    source_map: SourceMap,
    lex_errors: Vec<LexError>,
    parse_errors: Vec<ParseError>,
    declarations: Vec<Declaration>,
}

impl FrontEnd {
    /// Add one file. `original` is the author's text, which ranges are read
    /// against; `sema_source` is what is compiled, at the same offsets.
    fn read(&mut self, path: PathBuf, original: &str, sema_source: &str) -> SourceId {
        let source_id = self.source_map.add_file(path, original.to_string());
        let (tokens, lex_errors) = tokenize_recovering(sema_source, source_id);
        let (program, parse_errors) = axle_parser::parse_recovering(tokens);
        self.lex_errors.extend(lex_errors);
        self.parse_errors.extend(parse_errors);
        self.declarations.extend(program.declarations);
        source_id
    }

    /// Analyse all the files as one program, seen from `source_id` at `path`.
    fn into_report(self, source_id: SourceId, path: &Path) -> AnalysisReport {
        // Sema reads the span of each declaration, never the program's own, which
        // several files could not share.
        let program = Program::new(self.declarations, Span::new(0, 0));
        let (hir, semantic_errors) =
            axle_sema::analyze_recovering(&program, options_for(Some(path)));
        let analysis = Analysis::of(hir, &self.source_map);
        AnalysisReport {
            source_map: Arc::new(self.source_map),
            source_id,
            lex_errors: self.lex_errors,
            parse_errors: self.parse_errors,
            semantic_errors,
            unresolved_imports: Vec::new(),
            analysis: Some(Arc::new(analysis)),
        }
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

/// The text of the open buffers, which wins over what the disk holds.
#[derive(Debug, Default)]
pub struct OpenBuffers {
    texts: HashMap<PathBuf, String>,
    /// Buffers with no place on disk (an untitled one), which no file imports.
    unsaved: HashMap<Url, String>,
}

impl OpenBuffers {
    /// Add the buffer the editor holds for `uri`.
    pub fn insert(&mut self, uri: &Url, text: String) {
        match uri.to_file_path() {
            Ok(path) => self.insert_file(&path, text),
            Err(()) => {
                self.unsaved.insert(uri.clone(), text);
            }
        }
    }

    fn insert_file(&mut self, path: &Path, text: String) {
        self.texts.insert(canon(path), text);
    }

    /// The buffer of `uri`, `None` when it is not open.
    pub fn text_of(&self, uri: &Url) -> Option<&str> {
        let text = match uri.to_file_path() {
            Ok(path) => self.texts.get(&canon(&path)),
            Err(()) => self.unsaved.get(uri),
        };
        text.map(String::as_str)
    }

    fn read(&self, path: &Path) -> io::Result<String> {
        match self.texts.get(&canon(path)) {
            Some(text) => Ok(text.clone()),
            None => fs::read_to_string(path),
        }
    }
}

/// What the unit an analysis read is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
enum UnitExtent {
    /// Exactly the files the project's entry reaches, so any file of it would
    /// have been analysed as part of the same unit.
    Project { entry: PathBuf },
    /// The unit of one file: it holds a file the entry does not reach, or it could
    /// not be assembled.
    ThisFileOnly,
}

impl UnitExtent {
    /// The walk visits the dependencies, then the entry, then the active file, each
    /// after what it imports: the entry is last exactly when it had already reached
    /// the active file.
    fn of(model: &ProjectModel, files: &[UnitFile]) -> Self {
        let last = files.last().map(|file| canon(&file.path));
        match last.as_ref() == Some(&model.entry) {
            true => Self::Project {
                entry: model.entry.clone(),
            },
            false => Self::ThisFileOnly,
        }
    }
}

/// The analysis of one compilation unit, asked for one of its files.
#[derive(Debug)]
pub struct AnalyzedUnit {
    /// The report of the file the analysis was asked for.
    pub report: AnalysisReport,
    extent: UnitExtent,
}

impl AnalyzedUnit {
    /// The report an analysis asked for `file` would give, when this one already
    /// holds it. `None` for a file outside the unit, or whose own unit differs.
    pub fn report_of(&self, file: &Path) -> Option<AnalysisReport> {
        let UnitExtent::Project { entry } = &self.extent else {
            return None;
        };
        let file = canon(file);
        let source_id = self
            .report
            .source_map
            .files()
            .iter()
            .find(|source| canon(&source.path) == file)?
            .id;
        let project = axle_project::model::discover(&file);
        (project.entry == *entry).then(|| {
            let report = AnalysisReport {
                source_id,
                ..self.report.clone()
            };
            report.following_imports(&file, &project)
        })
    }

    fn alone(active: &Path, text: &str) -> Self {
        Self {
            report: analyze_once(text, active.to_string_lossy().as_ref()),
            extent: UnitExtent::ThisFileOnly,
        }
    }
}

/// [`analyze_unit`] for one buffer, every sibling being read from disk.
pub fn analyze_project(model: &ProjectModel, active: &Path, active_text: &str) -> AnalysisReport {
    let mut buffers = OpenBuffers::default();
    buffers.insert_file(active, active_text.to_string());
    analyze_unit(model, active, &buffers).report
}

/// Analyse the whole compilation unit `active` belongs to: the project's entry,
/// what it imports, and the path dependencies. An open file is read from its
/// buffer, the others from disk.
///
/// A unit that cannot be assembled, or does not hold `active`, falls back to that
/// file alone, so a broken sibling never blanks its diagnostics.
pub fn analyze_unit(model: &ProjectModel, active: &Path, buffers: &OpenBuffers) -> AnalyzedUnit {
    let extra = [active.to_path_buf()];
    let read = |path: &Path| buffers.read(path);
    let files = axle_project::unit::compilation_unit(model, &extra, &read).unwrap_or_default();

    let active_file = canon(active);
    let mut front = FrontEnd::default();
    let mut active_id = None;
    for file in &files {
        let source_id = front.read(file.path.clone(), &file.original, &file.sema_source);
        if canon(&file.path) == active_file {
            active_id = Some(source_id);
        }
    }
    let unit = match active_id {
        Some(source_id) => AnalyzedUnit {
            report: front.into_report(source_id, active),
            extent: UnitExtent::of(model, &files),
        },
        None => AnalyzedUnit::alone(active, &buffers.read(active).unwrap_or_default()),
    };
    AnalyzedUnit {
        report: unit.report.following_imports(active, model),
        extent: unit.extent,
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
