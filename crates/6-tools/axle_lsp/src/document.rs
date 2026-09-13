//! Per-file state: rope for edits + cached [`AnalysisReport`].
//!
//! Each `Document` owns the most recent analysis result. Handlers
//! that only need to *read* the HIR (hover, goto-def, document
//! symbols, completion) query the cached report; `didChange` is the
//! only place that mutates the rope and re-runs the pipeline.

use std::path::PathBuf;

use ropey::Rope;

use crate::analysis::{Analysis, AnalysisReport};
use crate::doc_comments::DocComments;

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
    /// The most recent analysis where sema succeeded. Preserved
    /// across subsequent edits that break compilation so code
    /// actions, completion, and hover can keep functioning while
    /// the user types. Cleared by `replace_all` because the
    /// source positions in the old HIR no longer match the new
    /// rope.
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
