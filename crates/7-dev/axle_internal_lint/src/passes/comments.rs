//! Reading a comment out of a source line.
//!
//! The text rules read the source rather than the syntax tree, because `syn`
//! discards `//` comments. They have to agree on what a line's comment *is*, or
//! two rules over the same line would answer differently — so the reading lives
//! here once.
//!
//! A `//` inside a string literal is not a comment, and the vocabulary a rule
//! forbids can legitimately appear in one (a URL, a doc example, a sample).
//! Scanned character by character rather than split on the first `//`, so
//! `"https://x"` does not make the rest of the line a comment.

/// The comment part of a line, or `None` when there is none.
pub(super) fn comment_of(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut in_string = false;
    let mut escaped = false;
    let mut i = 0;
    while i < bytes.len() {
        // A character literal holding a quote opens no string, and reading it
        // as one would hide the comment that follows on the same line.
        if !in_string {
            if let Some(len) = quote_char_literal_at(bytes, i) {
                i += len;
                continue;
            }
        }
        match bytes[i] {
            b'\\' if in_string => escaped = !escaped,
            b'"' if !escaped => in_string = !in_string,
            b'/' if !in_string && bytes.get(i + 1) == Some(&b'/') => return Some(&line[i..]),
            b'*' if !in_string && i > 0 && bytes[i - 1] == b'/' => return Some(&line[i - 1..]),
            _ => escaped = false,
        }
        i += 1;
    }
    None
}

/// The byte length of a character literal holding a double quote at `at`, or
/// `None` when none starts there. Both spellings are legal Rust and both carry
/// a quote that closes nothing. A `b`-prefixed byte literal needs no entry: the
/// `b` is an ordinary character here and the quote after it starts the same
/// shape.
fn quote_char_literal_at(bytes: &[u8], at: usize) -> Option<usize> {
    [&b"'\"'"[..], &b"'\\\"'"[..]]
        .into_iter()
        .find(|lit| bytes.get(at..at + lit.len()) == Some(*lit))
        .map(<[u8]>::len)
}
