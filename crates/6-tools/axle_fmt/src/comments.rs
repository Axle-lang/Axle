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
//! statement (leading / standalone granularity).

use crate::doc::{text, Doc};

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

/// A source-ordered, drainable list of the source's comments.
#[derive(Debug, Default)]
pub struct Trivia {
    comments: Vec<Comment>,
    next: usize,
}

impl Trivia {
    /// Scan `source` for every comment, in source order.
    pub fn scan(source: &str) -> Self {
        Trivia {
            comments: scan_comments(source),
            next: 0,
        }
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
    });
    close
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
