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

    /// Turn a [`crate::Span`] into a pair of 0-based `(line, character)`
    /// positions suitable for the Language Server Protocol's
    /// `Position` type.
    ///
    /// Audit V4 §19 L.PRE.2 + §3.10 BUG-LSP-01: the LSP wire format
    /// uses 0-based line numbers and 0-based **UTF-16 code unit**
    /// `character` offsets. Before this fix, the helper surfaced
    /// UTF-8 byte offsets — VS Code's default (UTF-16) client
    /// therefore reported diagnostics one column too far right for
    /// every multi-byte character earlier on the line. We now
    /// convert each `character` through `column_bytes_to_utf16`
    /// on the way out.
    ///
    /// Returns `None` if the span's source isn't known to this map
    /// or if the start / end offsets are out of range.
    pub fn span_to_lsp_range(&self, span: crate::Span) -> Option<LspRange> {
        let file = self.file(span.source)?;
        let start = self.locate(span.source, span.start)?;
        let end = self.locate(span.source, span.end)?;
        let start_char =
            column_bytes_to_utf16(&file.text, span.start, start.column.saturating_sub(1));
        let end_char = column_bytes_to_utf16(&file.text, span.end, end.column.saturating_sub(1));
        Some(LspRange {
            start: LspPosition {
                line: start.line.saturating_sub(1),
                character: start_char,
            },
            end: LspPosition {
                line: end.line.saturating_sub(1),
                character: end_char,
            },
        })
    }
}

/// Convert a UTF-8 byte column into its UTF-16 code-unit count,
/// measured from the start of the line that contains `offset`.
///
/// `col_bytes` is already relative to the line start (the
/// `column - 1` form produced by [`SourceMap::locate`]); the
/// function re-walks that stretch of bytes in the source text to
/// count UTF-16 code units instead of bytes. Falls back to the
/// byte count when the slice isn't valid UTF-8 (shouldn't happen
/// — `SourceFile::text` is a `String`).
fn column_bytes_to_utf16(text: &str, offset: u32, col_bytes: u32) -> u32 {
    let end = offset as usize;
    let start = end.saturating_sub(col_bytes as usize);
    let Some(slice) = text.get(start..end) else {
        return col_bytes;
    };
    slice.chars().map(|c| c.len_utf16() as u32).sum()
}

/// Zero-based `(line, character)` position in LSP wire format.
/// `character` counts **UTF-16 code units** from the start of the
/// line, per the LSP 3.17 default encoding (`utf-16`). Audit §3.10
/// fixed this to stop VS Code's default (UTF-16) client from
/// rendering diagnostics one column to the right of every
/// multi-byte character.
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

    /// Audit §3.10 / BUG-LSP-01: `character` counts UTF-16 code
    /// units, not UTF-8 bytes. The accented `é` is 2 bytes in UTF-8
    /// but 1 code unit in UTF-16 — before the fix, a diagnostic one
    /// character past `é` pointed one column too far right in VS Code.
    #[test]
    fn span_to_lsp_range_uses_utf16_characters() {
        use crate::Span;
        let mut sm = SourceMap::new();
        // Line: "é x" — `é` = 2 bytes, ` ` = 1 byte, `x` = 1 byte.
        // Byte offsets: 0..2 = é, 2 = ' ', 3 = 'x'. Target: span
        // covering just `x` (bytes 3..4) should yield character 2
        // in UTF-16 (é is 1 code unit + ' ' is 1 code unit).
        let id = sm.add_file(PathBuf::from("x.axle"), "é x".into());
        let range = sm.span_to_lsp_range(Span::with_source(id, 3, 4)).unwrap();
        assert_eq!(range.start.line, 0);
        assert_eq!(
            range.start.character, 2,
            "character must be UTF-16 code-unit count (2), not UTF-8 bytes (3)"
        );
    }
}
