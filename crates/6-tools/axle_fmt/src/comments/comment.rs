//! One recovered comment and how it re-emits.
//!
//! Entry: a lexer comment span and the source it indexes. Exit: a [`Comment`]
//! whose lines are cleaned for re-indenting — a block comment keeps the
//! conventional ` * ` rail, a line comment loses its trailing whitespace.

use axle_lexer::{CommentForm, CommentSpan};

use crate::doc::Doc;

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
    /// Read the comment `span` covers out of `source`.
    pub(super) fn read(source: &str, span: &CommentSpan) -> Comment {
        let start = span.span.start();
        let end = span.span.end() as usize;
        let raw = source.get(start as usize..end).unwrap_or("");
        match span.form {
            CommentForm::Block => Comment {
                start,
                lines: raw
                    .split('\n')
                    .enumerate()
                    .map(|(index, line)| frame_block_line(index, line))
                    .collect(),
                block: true,
                // A comment with code after it on its line leads that code, and
                // the blank that follows belongs to the code's line.
                blank_after: !code_follows(source, end) && blank_line_after(source, end),
            },
            CommentForm::Line | CommentForm::Doc => Comment {
                start,
                lines: vec![raw.trim_end().to_string()],
                block: false,
                blank_after: blank_line_after(source, end),
            },
        }
    }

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

    /// The comment as a document: each cleaned line on its own line.
    pub fn to_doc(&self) -> Doc {
        let mut parts = Vec::with_capacity(self.lines.len().saturating_mul(2));
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                parts.push(Doc::HardLine);
            }
            // The document owns its text; the comment stays readable after.
            parts.push(Doc::text(line.clone()));
        }
        Doc::Concat(parts)
    }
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
    while i < bytes.len() && bytes.get(i) != Some(&b'\n') {
        i += 1;
    }
    if i >= bytes.len() {
        return false;
    }
    i += 1;
    while matches!(bytes.get(i), Some(b' ' | b'\t' | b'\r')) {
        i += 1;
    }
    bytes.get(i) == Some(&b'\n')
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
