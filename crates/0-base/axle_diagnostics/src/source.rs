//! Source-file identity, byte offsets, and source maps.
//!
//! Per-file [`SourceId`]s are carried on every [`crate::Span`]. This
//! machinery lives in the diagnostics crate so the renderer is
//! colocated with the position machinery.

use std::path::PathBuf;

use crate::Span;

/// Identifier for a source file in a [`SourceMap`].
///
/// A compilation unit may pull in multiple source files (main + imports);
/// each gets its own `SourceId`. The parser attaches the correct
/// `SourceId` to every [`Span`] it emits.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct SourceId(pub u32);

impl SourceId {
    /// Placeholder source id used for synthetic nodes (ctor bodies,
    /// vtables, etc.) and call sites not threaded through a real
    /// [`SourceMap`]. Distinct from any real file id.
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
    /// An empty map: no file registered yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a source file and return its `SourceId`.
    pub fn add_file(&mut self, path: PathBuf, text: String) -> SourceId {
        let index = u32::try_from(self.files.len())
            .ok()
            .filter(|index| *index != SourceId::ANONYMOUS.0)
            .expect("a source map holds fewer files than the anonymous id reserves");
        let id = SourceId(index);
        self.files.push(SourceFile::new(id, path, text));
        id
    }

    /// The file registered under `id`; `None` for the anonymous id and for an id this map never minted.
    pub fn file(&self, id: SourceId) -> Option<&SourceFile> {
        if id.is_anonymous() {
            None
        } else {
            self.files.get(id.0 as usize)
        }
    }

    /// Every registered file, in registration order.
    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }

    /// Resolve a `(SourceId, byte_offset)` pair to a `Location`.
    /// Returns `None` for anonymous / unknown source ids or
    /// out-of-range offsets.
    pub fn locate(&self, source: SourceId, byte_offset: u32) -> Option<Location> {
        let file = self.file(source)?;
        if byte_offset as usize > file.text.len() {
            return None;
        }
        let line_idx = file
            .line_starts
            .partition_point(|&s| s <= byte_offset)
            .saturating_sub(1);
        let line_start = *file.line_starts.get(line_idx)?;
        let column = byte_offset.saturating_sub(line_start);
        Some(Location {
            path: file.path.clone(),
            line: u32::try_from(line_idx)
                .unwrap_or(u32::MAX)
                .saturating_add(1),
            column: column.saturating_add(1),
        })
    }

    /// Turn a [`Span`] into a pair of 0-based `(line, character)`
    /// positions suitable for the Language Server Protocol's
    /// `Position` type.
    ///
    /// LSP uses 0-based line numbers and 0-based **UTF-16 code unit**
    /// `character` offsets. Each `character` is converted through
    /// `column_bytes_to_utf16` on the way out so VS Code's default
    /// (UTF-16) client places diagnostics at the right column on
    /// lines with multi-byte characters.
    ///
    /// Returns `None` if the span's source isn't known to this map
    /// or if the start / end offsets are out of range.
    pub fn span_to_lsp_range(&self, span: Span) -> Option<LspRange> {
        let primary = span.primary();
        let file = self.file(primary.source)?;
        let start = self.locate(primary.source, primary.start)?;
        let end = self.locate(primary.source, primary.end)?;
        let start_char =
            column_bytes_to_utf16(&file.text, primary.start, start.column.saturating_sub(1));
        let end_char = column_bytes_to_utf16(&file.text, primary.end, end.column.saturating_sub(1));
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
/// byte count when the offset does not fall on a character boundary,
/// where no UTF-16 count of that stretch exists.
fn column_bytes_to_utf16(text: &str, offset: u32, col_bytes: u32) -> u32 {
    let end = offset as usize;
    let start = end.saturating_sub(col_bytes as usize);
    let Some(slice) = text.get(start..end) else {
        return col_bytes;
    };
    slice.chars().map(|c| c.len_utf16() as u32).sum()
}

/// Convert a UTF-16 code-unit column (an LSP `Position::character`) into a
/// UTF-8 byte offset within `line_text`, measured from the line start.
///
/// The inverse of the column conversion [`span_to_lsp_range`] applies on
/// the way out: an editor reports the cursor column in UTF-16 code units
/// (the LSP 3.17 default encoding), and the byte offset is what
/// [`crate::Span`] and the rope index against. Clamps to the line's byte
/// length when `utf16_col` runs past the last character, and rounds a
/// column that lands inside a surrogate pair up to the next char
/// boundary.
///
/// [`span_to_lsp_range`]: SourceMap::span_to_lsp_range
pub fn column_utf16_to_bytes(line_text: &str, utf16_col: u32) -> u32 {
    let mut utf16 = 0u32;
    for (byte_idx, ch) in line_text.char_indices() {
        if utf16 >= utf16_col {
            return byte_idx as u32;
        }
        utf16 += ch.len_utf16() as u32;
    }
    line_text.len() as u32
}

/// Zero-based `(line, character)` position in LSP wire format.
/// `character` counts **UTF-16 code units** from the start of the
/// line, per the LSP 3.17 default encoding (`utf-16`).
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
            // Past 4 GiB the offsets saturate, which keeps the table sorted
            // where a wrapping cast would break the binary search over it.
            starts.push(u32::try_from(i + 1).unwrap_or(u32::MAX));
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
        let loc = sm.locate(id, 0).unwrap();
        assert_eq!(loc.line, 1);
        assert_eq!(loc.column, 1);
        let loc = sm.locate(id, 3).unwrap();
        assert_eq!(loc.line, 2);
        assert_eq!(loc.column, 1);
        let loc = sm.locate(id, 4).unwrap();
        assert_eq!(loc.line, 2);
        assert_eq!(loc.column, 2);
    }

    #[test]
    fn test_locate_offset_past_end_of_file_is_none() {
        let mut sm = SourceMap::new();
        let id = sm.add_file(PathBuf::from("x.axle"), "abc".into());
        assert!(
            sm.locate(id, 3).is_some(),
            "the end-of-file offset is valid"
        );
        assert!(sm.locate(id, 4).is_none());
        assert!(sm.locate(id, u32::MAX).is_none());
    }

    #[test]
    fn anonymous_source_has_no_file() {
        let sm = SourceMap::new();
        assert!(sm.file(SourceId::ANONYMOUS).is_none());
    }

    #[test]
    fn span_to_lsp_range_is_zero_based() {
        let mut sm = SourceMap::new();
        let id = sm.add_file(PathBuf::from("x.axle"), "ab\ncd\n".into());
        let range = sm.span_to_lsp_range(Span::with_source(id, 1, 4)).unwrap();
        assert_eq!(range.start.line, 0);
        assert_eq!(range.start.character, 1);
        assert_eq!(range.end.line, 1);
        assert_eq!(range.end.character, 1);
    }

    #[test]
    fn span_to_lsp_range_anonymous_returns_none() {
        let sm = SourceMap::new();
        assert!(sm.span_to_lsp_range(Span::new(0, 1)).is_none());
    }

    /// `character` counts UTF-16 code units, not UTF-8 bytes. The
    /// accented `é` is 2 bytes in UTF-8 but 1 code unit in UTF-16,
    /// so a diagnostic one character past `é` must report column 1
    /// (not 2) so VS Code lines up.
    #[test]
    fn span_to_lsp_range_uses_utf16_characters() {
        let mut sm = SourceMap::new();
        let id = sm.add_file(PathBuf::from("x.axle"), "é x".into());
        let range = sm.span_to_lsp_range(Span::with_source(id, 3, 4)).unwrap();
        assert_eq!(range.start.line, 0);
        assert_eq!(
            range.start.character, 2,
            "character must be UTF-16 code-unit count (2), not UTF-8 bytes (3)"
        );
    }

    /// `column_utf16_to_bytes` is the reverse of the `character` encoding:
    /// a UTF-16 column of 1 past the 2-byte `é` is byte offset 2.
    #[test]
    fn column_utf16_to_bytes_round_trips_multibyte() {
        assert_eq!(column_utf16_to_bytes("é x", 0), 0);
        assert_eq!(column_utf16_to_bytes("é x", 1), 2, "past `é` is byte 2");
        assert_eq!(column_utf16_to_bytes("é x", 2), 3, "the `x` is byte 3");
        // A column past the line end clamps to the line's byte length.
        assert_eq!(column_utf16_to_bytes("ab", 9), 2);
    }
}
