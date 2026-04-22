//! Per-file state: rope for edits + cached [`AnalysisReport`].
//!
//! Each `Document` owns the most recent analysis result. Handlers
//! that only need to *read* the HIR (hover, goto-def, document
//! symbols, completion) query the cached report; `didChange` is the
//! only place that mutates the rope and re-runs the pipeline.

use crate::analysis::{Analysis, AnalysisReport};
use ropey::Rope;

/// One open document in the LSP.
pub struct Document {
    pub rope: Rope,
    pub version: i32,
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
}

impl Document {
    pub fn new(text: &str, version: i32) -> Self {
        Self {
            rope: Rope::from_str(text),
            version,
            report: None,
            last_good_analysis: None,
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
    }

    /// Materialise the rope as a `String`. Allocates — callers that
    /// only need a slice of lines should query the rope directly.
    pub fn text(&self) -> String {
        self.rope.to_string()
    }
}
