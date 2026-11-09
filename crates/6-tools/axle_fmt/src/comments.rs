//! Comment recovery and re-emission.
//!
//! The lexer drops line and block comments (only `///` runs survive as
//! tokens) and the parser stores none of them on AST nodes, so the
//! formatter would silently delete every comment if it printed the AST
//! alone. This module re-scans the raw source for every comment with its
//! byte span — the same span-based recovery `axle_lexer::doc_scan` uses
//! for doc-blocks — and hands them to the lowering layer as a
//! source-ordered cursor.
//!
//! Entry invariant: the verbatim source string. Exit invariant: a
//! [`Trivia`] cursor whose comments are sorted by start offset; lowering
//! drains it in source order via [`Trivia::take_before`], so each comment
//! is re-emitted exactly once, ahead of the nearest following item or
//! statement (leading / standalone granularity). The scan also lifts the
//! `// fmt: off` / `// fmt: on` / `// fmt-ignore` directives into byte
//! ranges the lowering must slice verbatim — the directives themselves
//! stay ordinary comments and travel the normal path.

use crate::doc::{text, Doc};
use crate::source::line_start;

/// A line comment whose whole text opens a directive region. A directive
/// must own its line: a marker glued behind code is left alone (it reads
/// as prose, not as an instruction), and an unknown `// fmt: …` spelling
/// is prose too.
const FMT_OFF_MARKER: &str = "// fmt: off";
/// Closes an open [`FMT_OFF_MARKER`] region.
const FMT_ON_MARKER: &str = "// fmt: on";
/// Skips the one construct written on the next line.
const FMT_IGNORE_MARKER: &str = "// fmt-ignore";

/// One recovered comment with its start offset and cleaned lines.
#[derive(Debug, Clone)]
pub struct Comment {
    /// Byte offset of the opening `/`.
    pub start: u32,
    /// Cleaned text lines, ready to re-emit. A line comment yields one
    /// line; a block comment yields its framed lines.
    pub lines: Vec<String>,
    /// A block (`/* */`, `/** */`) rather than a line (`//`, `///`).
    pub block: bool,
    /// The line after the comment is blank.
    ///
    /// The separation an author leaves *under* a banner belongs to the
    /// comment, not to the node below it: a reordered run would otherwise
    /// glue the banner to whatever import the sort moved to the top.
    pub blank_after: bool,
}

impl Comment {
    /// Whether this comment is *documentation* — a `///` line run or a
    /// `/** … */` block — rather than an ordinary `//` / `/* … */` remark.
    ///
    /// Mirrors the opener test `axle_lexer::doc_scan` applies, so the
    /// formatter agrees with the compiler on which comments document the
    /// declaration that follows them. The degenerate empty `/**/` carries
    /// no prose and documents nothing.
    pub fn is_doc(&self) -> bool {
        match self.lines.first() {
            Some(first) if self.block => first.starts_with("/**") && first != "/**/",
            Some(first) => first.starts_with("///"),
            None => false,
        }
    }
}

/// A byte range the lowering must re-emit untouched: opened by a
/// [`FMT_OFF_MARKER`] line (through the matching [`FMT_ON_MARKER`], or the
/// end of source), or by a [`FMT_IGNORE_MARKER`] (through the end of the
/// following line, so the construct written there is skipped alone).
#[derive(Debug, Clone, Copy)]
pub struct FmtOffRegion {
    /// First byte of the marker's own line.
    pub start: u32,
    /// First byte past the region (exclusive).
    pub end: u32,
}

/// A source-ordered, drainable list of the source's comments.
#[derive(Debug, Default)]
pub struct Trivia {
    comments: Vec<Comment>,
    next: usize,
    fmt_off: Vec<FmtOffRegion>,
}

impl Trivia {
    /// Scan `source` for every comment and formatting directive, in source
    /// order.
    pub fn scan(source: &str) -> Self {
        let comments = scan_comments(source);
        let fmt_off = fmt_off_regions(source, &comments);
        Trivia {
            comments,
            next: 0,
            fmt_off,
        }
    }

    /// Forget the regions that open inside one of `extents`: a directive written
    /// in an item's body is an ordinary comment, and a `// fmt: off` there with no
    /// `// fmt: on` would otherwise fence every item after it.
    pub fn discard_regions_inside(&mut self, extents: &[(u32, u32)]) {
        self.fmt_off.retain(|r| {
            !extents
                .iter()
                .any(|&(start, end)| r.start > start && r.start < end)
        });
    }

    /// Whether the construct beginning at `start` opens inside a region the
    /// formatter must leave untouched.
    ///
    /// The question is where the construct *starts*, not whether its extent
    /// overlaps the region: a directive written inside a function body is an
    /// ordinary comment (the item-level contract), and the function's span
    /// covers it without the function being the thing the author fenced.
    pub fn is_fmt_off(&self, start: u32) -> bool {
        self.fmt_off
            .iter()
            .any(|r| start >= r.start && start < r.end)
    }

    /// Drain and return every not-yet-emitted comment that begins before
    /// byte offset `pos`.
    pub fn take_before(&mut self, pos: u32) -> Vec<Comment> {
        let mut out = Vec::new();
        while self.next < self.comments.len() && self.comments[self.next].start < pos {
            out.push(self.comments[self.next].clone());
            self.next += 1;
        }
        out
    }

    /// Take the next comment if it sits on the same source line as byte
    /// `after` — i.e. no newline separates `after` from the comment's start.
    /// This is the trailing-comment case (`stmt;  // note`): the comment must
    /// stay on its statement's line, not be hoisted onto its own line above
    /// the following node (which is what [`take_before`] would do). Returns
    /// `None` when the next comment is on a later line (a leading/standalone
    /// comment) or none remains.
    pub fn take_trailing(&mut self, src: &str, after: u32) -> Option<Comment> {
        let c = self.comments.get(self.next)?;
        if c.start < after {
            return None;
        }
        let gap = src.get(after as usize..c.start as usize)?;
        if gap.contains('\n') {
            return None;
        }
        let taken = self.comments[self.next].clone();
        self.next += 1;
        Some(taken)
    }

    /// Whether any comment remains undrained.
    #[cfg(test)]
    pub fn has_remaining(&self) -> bool {
        self.next < self.comments.len()
    }

    /// Whether the next undrained comment begins before byte offset `pos`,
    /// without consuming it. Lets a caller that would re-emit a span itself
    /// (a compacted single-line block) detect interior comments it cannot
    /// preserve and defer to the multi-line form that drains them properly.
    pub fn has_comment_before(&self, pos: u32) -> bool {
        self.comments.get(self.next).is_some_and(|c| c.start < pos)
    }

    /// Whether any comment still undrained begins in `start..end`, without
    /// consuming it. A range question rather than a next-one question:
    /// reordering a run of siblings would change which node each comment
    /// drains onto, so a caller sorts only when the whole range is clear.
    pub fn has_comment_between(&self, start: u32, end: u32) -> bool {
        self.comments[self.next..]
            .iter()
            .any(|c| c.start >= start && c.start < end)
    }
}

/// Render one comment as a document: each cleaned line on its own line.
pub fn comment_doc(c: &Comment) -> Doc {
    let mut parts = Vec::with_capacity(c.lines.len().saturating_mul(2));
    for (i, line) in c.lines.iter().enumerate() {
        if i > 0 {
            parts.push(Doc::HardLine);
        }
        parts.push(text(line.clone()));
    }
    Doc::Concat(parts)
}

/// Walk the bytes, tracking string / char state so a `//` or `/*` inside
/// a literal is not mistaken for a comment.
fn scan_comments(source: &str) -> Vec<Comment> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < len {
        match bytes[i] {
            b'"' => i = skip_quoted(bytes, i, b'"'),
            b'\'' => i = skip_quoted(bytes, i, b'\''),
            b'/' if i + 1 < len && bytes[i + 1] == b'/' => {
                i = scan_line(source, bytes, i, &mut out)
            }
            b'/' if i + 1 < len && bytes[i + 1] == b'*' => {
                i = scan_block(source, bytes, i, &mut out)
            }
            _ => i += 1,
        }
    }
    out
}

/// Collect a `//` … end-of-line comment opened at `start`.
fn scan_line(source: &str, bytes: &[u8], start: usize, out: &mut Vec<Comment>) -> usize {
    let len = bytes.len();
    let mut k = start;
    while k < len && bytes[k] != b'\n' {
        k += 1;
    }
    let raw = source[start..k].trim_end().to_string();
    out.push(Comment {
        start: start as u32,
        lines: vec![raw],
        block: false,
        blank_after: blank_line_after(source, k),
    });
    k
}

/// Collect a `/* … */` block comment opened at `start`, framing each
/// continuation line so a re-indent keeps the conventional ` * ` rail.
fn scan_block(source: &str, bytes: &[u8], start: usize, out: &mut Vec<Comment>) -> usize {
    let len = bytes.len();
    let mut j = start + 2;
    while j + 1 < len && !(bytes[j] == b'*' && bytes[j + 1] == b'/') {
        j += 1;
    }
    let close = if j + 1 < len { j + 2 } else { len };
    let inner = &source[start..close];
    let lines = inner
        .split('\n')
        .enumerate()
        .map(|(i, raw)| frame_block_line(i, raw))
        .collect();
    out.push(Comment {
        start: start as u32,
        lines,
        block: true,
        // A comment with code after it on its line leads that code, and the blank
        // that follows belongs to the code's line.
        blank_after: !code_follows(source, close) && blank_line_after(source, close),
    });
    close
}

/// Whether anything but whitespace follows `end` on its line.
fn code_follows(source: &str, end: usize) -> bool {
    source
        .get(end..)
        .and_then(|rest| rest.lines().next())
        .is_some_and(|rest| !rest.trim().is_empty())
}

/// Whether the line following the one that ends at `end` is blank.
fn blank_line_after(source: &str, end: usize) -> bool {
    let bytes = source.as_bytes();
    let mut i = end;
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    if i >= bytes.len() {
        return false;
    }
    i += 1;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r') {
        i += 1;
    }
    i < bytes.len() && bytes[i] == b'\n'
}

/// Reframe one line of a block comment: the first line is kept verbatim
/// (trailing-trimmed); a continuation that opens with `*` keeps a single
/// leading space so the rail aligns under the `/**`, otherwise it is
/// left-trimmed.
fn frame_block_line(index: usize, raw: &str) -> String {
    if index == 0 {
        return raw.trim_end().to_string();
    }
    let body = raw.trim();
    if body.starts_with('*') {
        format!(" {}", body)
    } else {
        body.to_string()
    }
}

/// Lift the formatting directives out of the scanned comments: `off`
/// regions run from their marker's line to the `on` marker's line (or the
/// end of source), an `ignore` region covers its own line plus the
/// following one — enough that the construct written there starts inside
/// it. A region is what the lowering tests a span against; the markers
/// themselves re-emit as the ordinary comments they are.
fn fmt_off_regions(source: &str, comments: &[Comment]) -> Vec<FmtOffRegion> {
    let len = source.len() as u32;
    let mut out = Vec::new();
    let mut open: Option<u32> = None;
    for c in comments {
        if c.block {
            continue;
        }
        let line = match c.lines.first() {
            Some(l) => l.as_str(),
            None => continue,
        };
        // A directive owns its line: one glued behind code reads as prose.
        if !source[line_start(source, c.start) as usize..c.start as usize]
            .trim()
            .is_empty()
        {
            continue;
        }
        match line {
            FMT_OFF_MARKER => {
                if open.is_none() {
                    open = Some(line_start(source, c.start));
                }
            }
            FMT_ON_MARKER => {
                if let Some(start) = open.take() {
                    out.push(FmtOffRegion {
                        start,
                        end: line_start(source, c.start),
                    });
                }
            }
            FMT_IGNORE_MARKER => out.push(FmtOffRegion {
                start: line_start(source, c.start),
                end: line_after_next_start(source, c.start, len),
            }),
            _ => {}
        }
    }
    if let Some(start) = open {
        out.push(FmtOffRegion { start, end: len });
    }
    out
}

/// First byte of the block of comment and annotation lines sitting directly
/// above `pos`, with no blank line between them and the construct.
///
/// A blank line *above* a member's doc comment is what separates that member
/// from the one before it, and a scanner that starts at the declaration
/// keyword cannot see it: the doc text sits between the blank and the
/// keyword. The sequencer's blank-line count and the field-alignment run
/// both ask this function instead, so a documented member keeps the author's
/// separation.
pub(crate) fn leading_block_start(src: &str, pos: u32) -> u32 {
    let mut start = line_start(src, pos);
    while start > 0 {
        let prev_end = start - 1;
        let prev_start = line_start(src, prev_end);
        let line = src
            .get(prev_start as usize..prev_end as usize)
            .unwrap_or("");
        let text = line.trim();
        if text.is_empty() {
            break;
        }
        let leads = text.starts_with("//")
            || text.starts_with("/*")
            || text.starts_with("*/")
            || text.starts_with('*')
            || text.starts_with('@');
        if !leads {
            break;
        }
        start = prev_start;
    }
    start
}

/// The end of the line below the one `pos` is on — the end of the region a
/// `// fmt-ignore` marker covers. The end of source when there is none.
fn line_after_next_start(source: &str, pos: u32, len: u32) -> u32 {
    let after = pos as usize;
    let next_line = match source.get(after..).and_then(|s| s.find('\n')) {
        Some(i) => after + i + 1,
        None => return len,
    };
    match source.get(next_line..).and_then(|s| s.find('\n')) {
        Some(i) => (next_line + i) as u32,
        None => len,
    }
}

/// Advance past a `"…"` / `'…'` literal opened at `open`, honouring
/// backslash escapes; the end of the slice when the literal never closes.
/// Shared with the member walk, which must not read a literal's body as
/// source either.
pub(crate) fn skip_quoted(bytes: &[u8], open: usize, quote: u8) -> usize {
    let len = bytes.len();
    let mut i = open + 1;
    while i < len {
        match bytes[i] {
            b'\\' => i += 2,
            c if c == quote => return i + 1,
            _ => i += 1,
        }
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scan_recovers_line_comment() {
        let mut t = Trivia::scan("// hello\nfn f() {}");
        let taken = t.take_before(9);
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].lines, vec!["// hello".to_string()]);
        assert!(!taken[0].block);
    }

    #[test]
    fn test_scan_ignores_slashes_inside_string() {
        let t = Trivia::scan("fn f() { let x = \"http://x\"; }");
        assert!(!t.has_remaining());
    }

    #[test]
    fn test_take_before_drains_in_order_once() {
        let mut t = Trivia::scan("// a\n// b\ncode");
        assert_eq!(t.take_before(5).len(), 1);
        assert_eq!(t.take_before(100).len(), 1);
        assert!(!t.has_remaining());
    }

    #[test]
    fn test_block_comment_frames_continuation_lines() {
        let mut t = Trivia::scan("/**\n * doc\n */\ncode");
        let taken = t.take_before(20);
        assert_eq!(taken.len(), 1);
        assert!(taken[0].block);
        assert_eq!(taken[0].lines[0], "/**");
        assert_eq!(taken[0].lines[1], " * doc");
    }
}
