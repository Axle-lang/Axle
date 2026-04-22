//! Per-file state: the rope for incremental edits plus the last-good
//! [`HirProgram`] so features that need analysis can query the most
//! recent successful result even while the current buffer fails to
//! parse.

use axle_hir::HirProgram;
use ropey::Rope;

/// One open document in the LSP.
///
/// The `rope` holds the current on-disk text as the client has last
/// sent it; `version` mirrors `lsp_types::VersionedTextDocumentIdentifier`
/// so we can drop stale responses. `last_good_hir` is updated whenever
/// an analysis run returns `Ok` and is never cleared on subsequent
/// errors — hover / go-to-def degrade gracefully to the previous good
/// snapshot instead of flickering.
pub struct Document {
    pub rope: Rope,
    pub version: i32,
    pub last_good_hir: Option<HirProgram>,
}

impl Document {
    pub fn new(text: &str, version: i32) -> Self {
        Self {
            rope: Rope::from_str(text),
            version,
            last_good_hir: None,
        }
    }

    /// Full-document replacement. Incremental edits (ranges applied to
    /// the rope) will be added in L.1+.
    pub fn replace_all(&mut self, text: &str, version: i32) {
        self.rope = Rope::from_str(text);
        self.version = version;
    }

    /// Full text as a `String`. Allocates; callers that only need
    /// line-level access should query the rope directly.
    pub fn text(&self) -> String {
        self.rope.to_string()
    }
}
