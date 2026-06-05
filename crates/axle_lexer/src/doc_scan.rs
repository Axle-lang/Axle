//! `/** … */` doc-block recovery from raw source.
//!
//! The tokenizer treats JSDoc / TS-doc `/** … */` comments the same as
//! any other block comment and **skips** them — they never reach the
//! token stream (only `///` runs survive as [`crate::Token::DocComment`]).
//! Tools that surface documentation (the API-reference generator, the
//! LSP hover / completion) therefore re-read the raw source through
//! this module to recover every block with its byte range and
//! framing-stripped lines.
//!
//! Entry invariant: input is the verbatim source string.
//! Exit invariant: a position-sorted list of blocks, each with the byte
//! offset just past its closing `*/` and the cleaned lines ready for a
//! `@param` / `@return` tag parser.

/// One `/** … */` block recovered from the source.
#[derive(Debug, Clone)]
pub struct DocBlock {
    /// Byte offset of the opening `/`.
    pub start: usize,
    /// Byte offset just past the closing `*/`. Used to test adjacency
    /// to a following declaration (only whitespace may sit between).
    pub end: usize,
    /// Framing-stripped lines (leading ` * ` removed), ready to feed a
    /// `@param` / `@return` tag parser.
    pub lines: Vec<String>,
}

/// Recover every `/** … */` block from `source`, in source order.
///
/// A light scanner that tracks string / char / line-comment state so a
/// `/*` inside a `"…"` literal or after `//` is not mistaken for a doc
/// block. Only `/**` blocks (not plain `/* */`, not the empty `/**/`)
/// are recorded; empty blocks (no prose) are dropped.
pub fn scan_doc_blocks(source: &str) -> Vec<DocBlock> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < len {
        match bytes[i] {
            b'"' => i = skip_quoted(bytes, i, b'"'),
            b'\'' => i = skip_quoted(bytes, i, b'\''),
            b'/' if i + 1 < len && bytes[i + 1] == b'/' => {
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < len && bytes[i + 1] == b'*' => {
                i = scan_one_block(source, bytes, i, &mut out);
            }
            _ => i += 1,
        }
    }
    out
}

/// Strip the JSDoc framing of a block's inner text into clean lines.
///
/// Each line typically reads ` * text`; we drop the leading whitespace,
/// one `*`, and one following space, then right-trim. Content
/// indentation *after* the `* ` is preserved so ASCII diagrams inside a
/// block survive. Leading and trailing blank lines are dropped.
pub fn clean_block_doc(inner: &str) -> Vec<String> {
    let mut lines: Vec<String> = inner
        .lines()
        .map(|line| {
            let body = line.trim_start();
            let body = match body.strip_prefix('*') {
                Some(rest) => rest.strip_prefix(' ').unwrap_or(rest),
                None => body,
            };
            body.trim_end().to_string()
        })
        .collect();
    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

/// Advance past a `"…"` / `'…'` literal opened at `open`, honouring
/// backslash escapes. Returns the index just past the closing quote
/// (or end of input on an unterminated literal).
fn skip_quoted(bytes: &[u8], open: usize, quote: u8) -> usize {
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

/// Scan the block comment opening at `start` (`bytes[start] == '/'`,
/// `bytes[start + 1] == '*'`). Pushes a [`DocBlock`] when it is a
/// non-empty `/**` doc block. Returns the index just past the closing
/// `*/`.
fn scan_one_block(source: &str, bytes: &[u8], start: usize, out: &mut Vec<DocBlock>) -> usize {
    let len = bytes.len();
    let mut j = start + 2;
    while j + 1 < len && !(bytes[j] == b'*' && bytes[j + 1] == b'/') {
        j += 1;
    }
    let (content_end, close_end) = if j + 1 < len { (j, j + 2) } else { (len, len) };
    // `/**` opener, and not the degenerate empty `/**/`.
    let is_doc = start + 2 < len && bytes[start + 2] == b'*' && close_end - start > 4;
    if is_doc {
        let lines = clean_block_doc(&source[start + 2..content_end]);
        if !lines.is_empty() {
            out.push(DocBlock {
                start,
                end: close_end,
                lines,
            });
        }
    }
    close_end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scan_doc_blocks_recovers_block_and_strips_framing() {
        let src = "/**\n * First line.\n * @param a the arg\n */\nfn f() {}";
        let blocks = scan_doc_blocks(src);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].lines,
            vec!["First line.".to_string(), "@param a the arg".to_string()]
        );
        // `end` lands just past the `*/`.
        assert_eq!(&src[blocks[0].end..blocks[0].end + 3], "\nfn");
    }

    #[test]
    fn test_scan_doc_blocks_ignores_plain_block_and_string() {
        let src = "/* not doc */\nfn g() : string { return \"/** in string */\"; }";
        assert!(scan_doc_blocks(src).is_empty());
    }

    #[test]
    fn test_scan_doc_blocks_skips_empty_block() {
        assert!(scan_doc_blocks("/***/\n/**  */").is_empty());
    }
}
