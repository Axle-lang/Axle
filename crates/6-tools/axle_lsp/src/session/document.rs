//! Per-file state: rope for edits + cached [`AnalysisReport`].
//!
//! Each `Document` owns the most recent analysis result. Handlers
//! that only need to *read* the HIR (hover, goto-def, document
//! symbols, completion) query the cached report; `didChange` is the
//! only place that mutates the rope and re-runs the pipeline.
//!
//! Which analysis a handler may read is the two-method door
//! [`Document::current_analysis`] / [`Document::name_analyses`]: the
//! offset-sensitivity of a query is named once here, so a handler reads the
//! policy rather than folding `report` and `last_good_analysis` itself.

use std::path::PathBuf;

use ropey::Rope;

use super::analysis::{Analysis, AnalysisReport};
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

/// One open document in the LSP.
pub struct Document {
    pub rope: Rope,
    pub version: i32,
    /// Filesystem path of this document, when its URI is a `file://`
    /// path. Lets path-aware features (local-module import completion)
    /// discover the project; `None` in tests and for non-file URIs.
    pub path: Option<PathBuf>,
    /// Most recent analysis result. `None` only during the brief
    /// window between `didOpen` inserting the document and the
    /// initial analysis landing — handlers must treat that
    /// case as "no info available" rather than erroring.
    pub report: Option<AnalysisReport>,
    /// The most recent analysis whose byte offsets still addressed the rope.
    /// Refreshed by `dispatch::reanalyze` whenever lex and parse both
    /// succeeded — sema errors do not disqualify it — and kept across later
    /// edits whose offset shift leaves the current report unable to serve a
    /// name lookup. Read through [`Document::name_analyses`]; a query that maps
    /// an offset to a node must not, since those offsets no longer address an
    /// edited rope.
    pub last_good_analysis: Option<Analysis>,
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
            doc_cache: DocCache::build(text),
        }
    }

    /// Full-document replacement (sync kind FULL — see server.rs).
    ///
    /// Clears `report` but intentionally keeps `last_good_analysis`:
    /// the old HIR's byte offsets no longer match the new rope, but
    /// its symbol *names* are still useful for handlers like code
    /// actions that suggest closest matches. Positions returned by
    /// such handlers come from the current diagnostic range, not
    /// from the stale HIR. Occasional stale suggestions are a
    /// smaller UX hit than losing the feature entirely while the
    /// user types through an error state.
    pub fn replace_all(&mut self, text: &str, version: i32) {
        self.rope = Rope::from_str(text);
        self.version = version;
        self.report = None;
        self.doc_cache = DocCache::build(text);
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
        Some((report, report.analysis.as_ref()?))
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
        if let Some(analysis) = self.report.as_ref().and_then(|r| r.analysis.as_ref()) {
            out.push((analysis, AnalysisOrigin::Current));
        }
        if let Some(analysis) = self.last_good_analysis.as_ref() {
            out.push((analysis, AnalysisOrigin::LastGood));
        }
        out
    }

    /// Materialise the rope as a `String`. Allocates — callers that
    /// only need a slice of lines should query the rope directly.
    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// The cached document source and its doc-comment scan (refreshed on
    /// every edit). Lets hover bind doc comments without re-materialising
    /// the rope and re-scanning every `/** … */` block per request.
    pub fn doc_comments(&self) -> (&str, &DocComments) {
        (&self.doc_cache.source, &self.doc_cache.comments)
    }
}
