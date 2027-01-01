//! Per-file state: rope for edits + cached [`AnalysisReport`].
//!
//! Each `Document` owns the most recent analysis result. Handlers
//! that only need to *read* the HIR (hover, goto-def, document
//! symbols, completion) query the cached report; `didChange` is the
//! only place that mutates the rope.
//!
//! An analysis enters through one door, [`Document::install`], which refuses one
//! that describes another text or that read the files before the one in place.
//!
//! Which analysis a handler may read is the two-method door
//! [`Document::current_analysis`] / [`Document::name_analyses`]: the
//! offset-sensitivity of a query is named once here, so a handler reads the
//! policy rather than folding `report` and `last_good_analysis` itself.

use std::borrow::Cow;
use std::mem;
use std::path::PathBuf;
use std::sync::Arc;

use ropey::Rope;
use tower_lsp::lsp_types::Position;

use axle_diagnostics::{SourceId, Span};

use axle_lexer::SpannedToken;

use super::analysis::{Analysis, AnalysisReport};
use super::code_tokens::code_tokens;
use super::conversions::{position_to_offset, to_tower_range};
use super::text_change::TextChange;
use crate::hover::doc_comments::DocComments;

/// Materialised source + its doc-comment scan, refreshed on every rope
/// change. `replace_all` (FULL document sync — see `server.rs`) is the
/// only path that mutates the rope, so this stays in lockstep with it.
struct DocCache {
    source: String,
    comments: DocComments,
}

impl DocCache {
    fn build(text: &str) -> Self {
        Self {
            source: text.to_string(),
            comments: DocComments::scan(text),
        }
    }
}

/// Where a name-resolving analysis came from, i.e. whether its byte offsets
/// still address the live rope. Only [`Current`](AnalysisOrigin::Current) may
/// answer an offset-derived query; a name lookup may read either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnalysisOrigin {
    /// The current report's analysis — its byte offsets match the rope.
    Current,
    /// The last snapshot whose offsets matched a rope, kept across edits that
    /// broke lex / parse (see [`Document::replace_all`]). Its names survive; its
    /// offsets do not address the edited rope.
    LastGood,
}

/// The order in which the open buffers were read: a later one saw every file at
/// least as fresh as an earlier one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SnapshotId(u64);

impl SnapshotId {
    /// The one that follows.
    pub(crate) fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// An analysis on its way into a document.
pub(crate) struct Landing {
    pub(crate) report: AnalysisReport,
    /// The version of the text it describes.
    pub(crate) version: i32,
    pub(crate) snapshot: SnapshotId,
}

/// An analysis no document reads any more. Dropping it may free a whole program,
/// so it is handed out of the document, to be dropped once that is unlocked.
#[derive(Default)]
#[must_use = "dropping it may free a program; do it outside the document's lock"]
pub(crate) struct Retired {
    _report: Option<AnalysisReport>,
    _analysis: Option<Arc<Analysis>>,
    _last_good: Option<Arc<Analysis>>,
    _before_edit: Option<Box<Document>>,
}

/// One open document in the LSP.
pub struct Document {
    pub rope: Rope,
    pub version: i32,
    /// Filesystem path of this document, when its URI is a `file://`
    /// path. Lets path-aware features (local-module import completion)
    /// discover the project; `None` in tests and for non-file URIs.
    pub path: Option<PathBuf>,
    /// The analysis of the text the rope holds. `None` from an edit (or the
    /// opening) until the analysis of that text lands — handlers must treat
    /// that case as "no info available" rather than erroring.
    pub report: Option<AnalysisReport>,
    /// The most recent analysis whose byte offsets still addressed the rope.
    /// Refreshed by [`Document::install`] whenever lex and parse both
    /// succeeded — sema errors do not disqualify it — and kept across later
    /// edits whose offset shift leaves the current report unable to serve a
    /// name lookup. Read through [`Document::name_analyses`]; a query that maps
    /// an offset to a node must not, since those offsets no longer address an
    /// edited rope.
    pub last_good_analysis: Option<Arc<Analysis>>,
    /// The document as it was when it last had a report, while the current text
    /// has none. Read through [`Document::before_the_edit`].
    before_edit: Option<Box<Document>>,
    /// When the buffers behind `report` were read.
    installed: SnapshotId,
    /// When the author last asked something inside this document; a later moment
    /// is greater.
    last_question: u64,
    /// Whether [`Document::release`] took the analyses away, so that the next
    /// question has to ask for one.
    released: bool,
    /// Source + doc-comment scan cached per rope version. Hover binds
    /// doc comments to declarations by re-reading the source; caching
    /// it here turns a per-request O(len) materialise-and-scan into one
    /// scan per edit.
    doc_cache: DocCache,
}

impl Document {
    pub fn new(text: &str, version: i32) -> Self {
        Self {
            rope: Rope::from_str(text),
            version,
            path: None,
            report: None,
            last_good_analysis: None,
            before_edit: None,
            installed: SnapshotId::default(),
            last_question: 0,
            released: false,
            doc_cache: DocCache::build(text),
        }
    }

    /// Full-document replacement (sync kind FULL — see server.rs).
    ///
    /// The report leaves with the text it describes, as one value that
    /// [`Self::before_the_edit`] still reads: its byte offsets no longer match
    /// the new rope. `last_good_analysis` stays, because its symbol *names* are
    /// still useful for handlers like code actions that suggest closest matches.
    /// Positions returned by such handlers come from the current diagnostic
    /// range, not from the stale HIR. Occasional stale suggestions are a
    /// smaller UX hit than losing the feature entirely while the
    /// user types through an error state.
    pub fn replace_all(&mut self, text: &str, version: i32) {
        let mut previous = mem::replace(self, Self::new(text, version));
        self.path.clone_from(&previous.path);
        self.last_good_analysis
            .clone_from(&previous.last_good_analysis);
        self.installed = previous.installed;
        self.last_question = previous.last_question;
        self.before_edit = match previous.report {
            Some(_) => {
                previous.before_edit = None;
                Some(Box::new(previous))
            }
            None => previous.before_edit,
        };
    }

    /// Make `landing` the analysis of this document. `Err` gives it back when it
    /// describes another version of the text, or when the one in place read the
    /// files later.
    pub(crate) fn install(&mut self, landing: Landing) -> Result<Retired, AnalysisReport> {
        let Landing {
            report,
            version,
            snapshot,
        } = landing;
        let overtaken = self.report.is_some() && snapshot < self.installed;
        if version != self.version || overtaken {
            return Err(report);
        }
        // The last-good slot backs the name policy alone. It moves only when lex
        // and parse both succeed, so a file broken mid-edit keeps its names.
        let offsets_valid = report.lex_errors.is_empty() && report.parse_errors.is_empty();
        let last_good = match (&report.analysis, offsets_valid) {
            (Some(analysis), true) => self.last_good_analysis.replace(Arc::clone(analysis)),
            (Some(_) | None, _) => None,
        };
        self.installed = snapshot;
        self.released = false;
        Ok(Retired {
            _report: self.report.replace(report),
            _analysis: None,
            _last_good: last_good,
            _before_edit: self.before_edit.take(),
        })
    }

    /// Every program this document keeps alive, the one before the last edit
    /// included. Two documents of one project name the same program.
    pub(crate) fn programs(&self) -> Vec<&Arc<Analysis>> {
        let current = self.report.as_ref().and_then(|r| r.analysis.as_ref());
        let before = self.before_edit.as_deref();
        current
            .into_iter()
            .chain(&self.last_good_analysis)
            .chain(before.map(Self::programs).unwrap_or_default())
            .collect()
    }

    /// Give up every program. The text, its version and its place on disk stay, so
    /// the document can be analysed again, and so do the errors found in it: a
    /// client that pulls its diagnostics still gets them.
    pub(crate) fn release(&mut self) -> Retired {
        self.released = true;
        Retired {
            _report: None,
            _analysis: self.report.as_mut().and_then(|r| r.analysis.take()),
            _last_good: self.last_good_analysis.take(),
            _before_edit: self.before_edit.take(),
        }
    }

    /// Note that the author asks something inside this document at `moment`, and
    /// say whether an analysis must be made for it: once after each release.
    #[must_use = "a released document stays without an analysis until one is asked for"]
    pub(crate) fn asked_at(&mut self, moment: u64) -> bool {
        self.last_question = moment;
        mem::take(&mut self.released)
    }

    /// When the author last asked something inside this document.
    pub(crate) fn last_question(&self) -> u64 {
        self.last_question
    }

    /// The document as it was before the edits no analysis has seen yet, and the
    /// place `position` had in it. `None` when the edits touch the word there:
    /// what it means now is not known.
    ///
    /// The answer describes the text of a moment ago. That suits a question about
    /// one place, asked while the author types elsewhere; an answer that *writes*
    /// (a rename, a quick fix) must wait for the current analysis.
    pub(crate) fn before_the_edit(&self, position: Position) -> Option<(&Document, Position)> {
        let before = self.before_edit.as_deref()?;
        let report = before.report.as_ref()?;
        let (old, new) = (&before.doc_cache.source, &self.doc_cache.source);
        let offset = position_to_offset(&self.rope, position)?;
        let origin = TextChange::between(old, new).origin_of(offset as usize)?;
        let origin = u32::try_from(origin).ok()?;
        let place = Span::with_source(report.source_id, origin, origin);
        let range = to_tower_range(report.source_map.span_to_lsp_range(place)?);
        Some((before, range.start))
    }

    /// The current analysis together with the report that carries its source
    /// map and id. The policy for every query that maps a byte offset to a
    /// node (hover, goto, references, scope of locals): the current report's
    /// HIR, whose spans address the live rope, and nothing else. `None` while
    /// no analysis has landed — the caller returns "no info" rather than
    /// resolving an offset against the stale [`last_good_analysis`].
    ///
    /// [`last_good_analysis`]: Document::last_good_analysis
    pub fn current_analysis(&self) -> Option<(&AnalysisReport, &Analysis)> {
        let report = self.report.as_ref()?;
        Some((report, report.analysis.as_deref()?))
    }

    /// The analyses to resolve symbol *names* from, in priority order, each
    /// labelled with its origin. The current analysis comes first; the
    /// last-good snapshot follows, so a name the current report dropped (a
    /// broken edit, or a full-document replacement that cleared `report`)
    /// still resolves. The policy for name lookups — completion labels,
    /// code-action typo matches, signature-help callee resolution. Empty when
    /// neither analysis exists.
    pub fn name_analyses(&self) -> Vec<(&Analysis, AnalysisOrigin)> {
        let mut out = Vec::new();
        if let Some(analysis) = self.report.as_ref().and_then(|r| r.analysis.as_deref()) {
            out.push((analysis, AnalysisOrigin::Current));
        }
        if let Some(analysis) = self.last_good_analysis.as_deref() {
            out.push((analysis, AnalysisOrigin::LastGood));
        }
        out
    }

    /// Materialise the rope as a `String`. Allocates — callers that
    /// only need a slice of lines should query the rope directly.
    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// The tokens of the text, taken from its analysis when there is one.
    pub(crate) fn code_tokens(&self) -> Cow<'_, [SpannedToken]> {
        match self.current_analysis() {
            Some((report, analysis)) => {
                let lexed = analysis.lexed();
                Cow::Borrowed(lexed.tokens_of(&report.source_map, report.source_id))
            }
            None => Cow::Owned(code_tokens(&self.doc_cache.source, SourceId::ANONYMOUS)),
        }
    }

    /// The cached document source and its doc-comment scan (refreshed on
    /// every edit). Lets hover bind doc comments without re-materialising
    /// the rope and re-scanning every `/** … */` block per request.
    pub fn doc_comments(&self) -> (&str, &DocComments) {
        (&self.doc_cache.source, &self.doc_cache.comments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::analysis::analyze_once;

    const TEXT: &str = "fn main() : i32 { let x = 1; return x; }\n";
    const BROKEN: &str = "fn main() : i32 { let x = ; return x; }\n";

    fn landing(text: &str, version: i32, snapshot: u64) -> Landing {
        Landing {
            report: analyze_once(text, "/tmp/scratch.axle"),
            version,
            snapshot: SnapshotId(snapshot),
        }
    }

    #[test]
    fn test_install_refuses_the_analysis_of_another_version() {
        let mut doc = Document::new(TEXT, 2);
        assert!(doc.install(landing(TEXT, 1, 1)).is_err());
        assert!(doc.report.is_none());
        assert!(doc.install(landing(TEXT, 2, 1)).is_ok());
        assert!(doc.report.is_some());
    }

    #[test]
    fn test_release_drops_every_program_and_asks_for_one_once() {
        let mut doc = Document::new(TEXT, 1);
        assert!(doc.install(landing(TEXT, 1, 1)).is_ok());
        doc.replace_all(BROKEN, 2);
        assert!(!doc.programs().is_empty(), "the last edit keeps a program");
        let program = Arc::downgrade(doc.programs()[0]);

        drop(doc.release());
        assert!(doc.programs().is_empty());
        assert!(program.upgrade().is_none(), "nothing else keeps it alive");
        assert_eq!(doc.text(), BROKEN);

        assert!(doc.asked_at(7), "the first question asks for an analysis");
        assert!(!doc.asked_at(8), "the next ones wait for it");
        assert!(doc.install(landing(BROKEN, 2, 2)).is_ok());
        assert!(!doc.asked_at(9));

        drop(doc.release());
        let report = doc.report.as_ref().expect("the errors stay");
        assert!(!report.parse_errors.is_empty());
    }

    #[test]
    fn test_install_refuses_an_analysis_that_read_the_files_earlier() {
        let mut doc = Document::new(TEXT, 1);
        assert!(doc.install(landing(TEXT, 1, 5)).is_ok());
        assert!(doc.install(landing(TEXT, 1, 4)).is_err());
        assert!(doc.install(landing(TEXT, 1, 6)).is_ok());
    }

    #[test]
    fn test_install_keeps_the_names_of_the_last_text_that_parsed() {
        let mut doc = Document::new(TEXT, 1);
        assert!(doc.install(landing(TEXT, 1, 1)).is_ok());
        let good = doc.last_good_analysis.clone().expect("a clean text");
        doc.replace_all(BROKEN, 2);
        assert!(doc.install(landing(BROKEN, 2, 2)).is_ok());
        let kept = doc.last_good_analysis.as_ref().expect("still there");
        assert!(Arc::ptr_eq(&good, kept));
    }

    #[test]
    fn test_install_shares_the_program_instead_of_copying_it() {
        let mut doc = Document::new(TEXT, 1);
        assert!(doc.install(landing(TEXT, 1, 1)).is_ok());
        let current = doc.report.as_ref().and_then(|r| r.analysis.as_ref());
        let last_good = doc.last_good_analysis.as_ref();
        assert!(Arc::ptr_eq(
            current.expect("a report"),
            last_good.expect("a clean text")
        ));
    }

    #[test]
    fn test_before_the_edit_maps_through_every_edit_since_the_report() {
        let mut doc = Document::new(TEXT, 1);
        assert!(doc.install(landing(TEXT, 1, 1)).is_ok());
        doc.replace_all(&format!("\n{TEXT}"), 2);
        doc.replace_all(&format!("\n// note\n{TEXT}"), 3);
        let (before, place) = doc
            .before_the_edit(Position::new(2, 22))
            .expect("the line only moved");
        assert_eq!(place, Position::new(0, 22));
        assert_eq!(before.version, 1);
    }

    #[test]
    fn test_before_the_edit_has_no_answer_once_a_report_landed() {
        let mut doc = Document::new(TEXT, 1);
        assert!(doc.before_the_edit(Position::new(0, 0)).is_none());
        assert!(doc.install(landing(TEXT, 1, 1)).is_ok());
        assert!(doc.before_the_edit(Position::new(0, 0)).is_none());
    }
}
