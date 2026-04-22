//! Per-file state: rope for edits + cached [`AnalysisReport`].
//!
//! Each `Document` owns the most recent analysis result. Handlers
//! that only need to *read* the HIR (hover, goto-def, document
//! symbols, completion) query the cached report; `didChange` is the
//! only place that mutates the rope and re-runs the pipeline.

use crate::analysis::AnalysisReport;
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
}

impl Document {
    pub fn new(text: &str, version: i32) -> Self {
        Self {
            rope: Rope::from_str(text),
            version,
            report: None,
        }
    }

    /// Full-document replacement (sync kind FULL — see server.rs).
    pub fn replace_all(&mut self, text: &str, version: i32) {
        self.rope = Rope::from_str(text);
        self.version = version;
        // The cached report now refers to stale source positions;
        // the server re-runs analysis immediately after every
        // replacement, so clearing it here guards against a handler
        // firing between `replace_all` and the re-analysis.
        self.report = None;
    }

    /// Materialise the rope as a `String`. Allocates — callers that
    /// only need a slice of lines should query the rope directly.
    pub fn text(&self) -> String {
        self.rope.to_string()
    }
}
