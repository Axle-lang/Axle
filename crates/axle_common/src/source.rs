//! Source-file identity, byte offsets, and source maps.
//!
//! See audit §4 (REARCHITECTURE) for the full design rationale. The
//! goal is to replace the fragile `span_shift.rs` global-offset
//! remapping with per-file [`SourceId`]s carried on every [`Span`].

use std::path::PathBuf;

/// Identifier for a source file in a [`SourceMap`].
///
/// A compilation unit may pull in multiple source files (main + imports);
/// each gets its own `SourceId`. The parser attaches the correct
/// `SourceId` to every [`Span`] it emits, which removes the need to
/// shift byte offsets when merging an imported module into the main
/// program (see `span_shift.rs`, superseded by this mechanism).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceId(pub u32);

impl SourceId {
    /// Placeholder source id used for synthetic nodes (ctor bodies,
    /// vtables, etc.) and legacy call sites not yet threaded through
    /// a real [`SourceMap`]. Distinct from any real file id.
    pub const ANONYMOUS: SourceId = SourceId(u32::MAX);

    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    pub const fn is_anonymous(self) -> bool {
        self.0 == Self::ANONYMOUS.0
    }
}

impl Default for SourceId {
    fn default() -> Self {
        Self::ANONYMOUS
    }
}

/// One loaded source file: path, full text, and line-start offsets
/// precomputed for fast `(offset) → (line, column)` lookups.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub id: SourceId,
    pub path: PathBuf,
    pub text: String,
    /// Byte offset of the start of each line, in ascending order.
    /// `line_starts[0] == 0` (line 1). `line_starts[n]` = byte after
    /// the `n`-th `\n`.
    pub line_starts: Vec<u32>,
}

impl SourceFile {
    /// Build a `SourceFile` from its path and text, precomputing
    /// `line_starts`.
    pub fn new(id: SourceId, path: PathBuf, text: String) -> Self {
        let line_starts = compute_line_starts(&text);
        Self {
            id,
            path,
            text,
            line_starts,
        }
    }
}

/// Resolved source location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    /// 1-based line number.
    pub line: u32,
    /// 1-based column number (UTF-8 byte offset within the line).
    pub column: u32,
}

/// Table of the compilation unit's source files.
///
/// A diagnostic renderer reads the `SourceFile` referenced by a
/// span's [`SourceId`] and uses `line_starts` to turn the byte range
/// into a `(line, column)` pair.
#[derive(Debug, Default, Clone)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a source file and return its `SourceId`.
    pub fn add_file(&mut self, path: PathBuf, text: String) -> SourceId {
        let id = SourceId(self.files.len() as u32);
        self.files.push(SourceFile::new(id, path, text));
        id
    }

    pub fn file(&self, id: SourceId) -> Option<&SourceFile> {
        if id.is_anonymous() {
            None
        } else {
            self.files.get(id.0 as usize)
        }
    }

    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }

    /// Resolve a `(SourceId, byte_offset)` pair to a `Location`.
    /// Returns `None` for anonymous / unknown source ids or
    /// out-of-range offsets.
    pub fn locate(&self, source: SourceId, byte_offset: u32) -> Option<Location> {
        let file = self.file(source)?;
        let line_idx = file
            .line_starts
            .partition_point(|&s| s <= byte_offset)
            .saturating_sub(1);
        let line_start = *file.line_starts.get(line_idx)?;
        let column = byte_offset.saturating_sub(line_start);
        Some(Location {
            path: file.path.clone(),
            line: line_idx as u32 + 1,
            column: column + 1,
        })
    }

    /// Turn a [`crate::Span`] into a pair of 0-based `(line, column)`
    /// positions suitable for the Language Server Protocol's
    /// `Position` type.
    ///
    /// Audit V4 §19 L.PRE.2 — the LSP wire format uses 0-based line
    /// numbers and 0-based UTF-16 column offsets. This helper takes
    /// care of the 1-based → 0-based translation and returns the
    /// start/end pair bundled together. Call sites can forward the
    /// pair directly into `tower-lsp::lsp_types::Range`.
    ///
    /// Returns `None` if the span's source isn't known to this map
    /// or if the start / end offsets are out of range.
    pub fn span_to_lsp_range(&self, span: crate::Span) -> Option<LspRange> {
        let start = self.locate(span.source, span.start)?;
        let end = self.locate(span.source, span.end)?;
        Some(LspRange {
            start: LspPosition {
                line: start.line.saturating_sub(1),
                character: start.column.saturating_sub(1),
            },
            end: LspPosition {
                line: end.line.saturating_sub(1),
                character: end.column.saturating_sub(1),
            },
        })
    }
}

/// Zero-based `(line, character)` position in LSP wire format.
/// UTF-16 indexing is what the protocol technically mandates;
/// we surface UTF-8 byte offsets and let the server adapter do
/// the UTF-8/UTF-16 dance if it cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspPosition {
    pub line: u32,
    pub character: u32,
}

/// Zero-based half-open range `[start, end)` matching LSP semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspRange {
    pub start: LspPosition,
    pub end: LspPosition,
}

fn compute_line_starts(text: &str) -> Vec<u32> {
    let mut starts = vec![0];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            starts.push((i + 1) as u32);
        }
    }
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anonymous_source_is_distinct() {
        assert!(SourceId::ANONYMOUS.is_anonymous());
        assert!(!SourceId::new(0).is_anonymous());
    }

    #[test]
    fn source_map_add_and_lookup() {
        let mut sm = SourceMap::new();
        let id = sm.add_file(PathBuf::from("main.axle"), "fn main()\n{\n}\n".into());
        assert_eq!(id, SourceId::new(0));
        let file = sm.file(id).unwrap();
        assert_eq!(file.path, PathBuf::from("main.axle"));
        // Line starts: 0 (line 1), 10 (line 2), 12 (line 3), 14 (line 4 empty).
        assert_eq!(file.line_starts, vec![0, 10, 12, 14]);
    }

    #[test]
    fn source_map_location() {
        let mut sm = SourceMap::new();
        let id = sm.add_file(PathBuf::from("x.axle"), "ab\ncd\n".into());
        // Offset 0 = line 1, col 1.
        let loc = sm.locate(id, 0).unwrap();
        assert_eq!(loc.line, 1);
        assert_eq!(loc.column, 1);
        // Offset 3 = 'c' = line 2, col 1.
        let loc = sm.locate(id, 3).unwrap();
        assert_eq!(loc.line, 2);
        assert_eq!(loc.column, 1);
        // Offset 4 = 'd' = line 2, col 2.
        let loc = sm.locate(id, 4).unwrap();
        assert_eq!(loc.line, 2);
        assert_eq!(loc.column, 2);
    }

    #[test]
    fn anonymous_source_has_no_file() {
        let sm = SourceMap::new();
        assert!(sm.file(SourceId::ANONYMOUS).is_none());
    }

    #[test]
    fn span_to_lsp_range_is_zero_based() {
        use crate::Span;
        let mut sm = SourceMap::new();
        let id = sm.add_file(PathBuf::from("x.axle"), "ab\ncd\n".into());
        // Range over "b\nc" — offsets 1..4.
        let range = sm.span_to_lsp_range(Span::with_source(id, 1, 4)).unwrap();
        assert_eq!(range.start.line, 0);
        assert_eq!(range.start.character, 1);
        assert_eq!(range.end.line, 1);
        assert_eq!(range.end.character, 1);
    }

    #[test]
    fn span_to_lsp_range_anonymous_returns_none() {
        use crate::Span;
        let sm = SourceMap::new();
        assert!(sm.span_to_lsp_range(Span::new(0, 1)).is_none());
    }
}
