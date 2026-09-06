//! `/** … */` block-doc binding for the extractor.
//!
//! The raw scan lives in [`axle_lexer::doc_scan`] (shared with the LSP);
//! this module wraps each recovered block with a `consumed` flag so the
//! [`super::Walker`] can bind each block to exactly one declaration (or
//! the module header) as it walks the token stream.

use axle_lexer::scan_doc_blocks;

/// One `/** … */` block, tagged with whether a declaration has claimed
/// it yet.
pub(super) struct BlockDoc {
    /// Byte offset just past the closing `*/`. Used to test adjacency
    /// to a following declaration (only whitespace may sit between).
    pub(super) end: usize,
    /// Framing-stripped lines, ready to feed the `@param` / `@return`
    /// tag parser.
    pub(super) lines: Vec<String>,
    /// Set once the block is bound to a declaration (or the module
    /// header) so it is never attached twice.
    pub(super) consumed: bool,
}

/// Recover every `/** … */` block from `source`, in source order.
pub(super) fn scan_block_docs(source: &str) -> Vec<BlockDoc> {
    scan_doc_blocks(source)
        .into_iter()
        .map(|b| BlockDoc {
            end: b.end,
            lines: b.lines,
            consumed: false,
        })
        .collect()
}
