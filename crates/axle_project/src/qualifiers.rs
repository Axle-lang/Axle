//! Module-alias qualifier rewriting, shared by the two consumers.
//!
//! When a file binds a module alias (`use crate::config;`), its
//! `config::X` reads refer to a symbol that, in the single-namespace
//! unit, is just `X`. Two rewrites are offered:
//!
//! - [`strip_qualifiers`] *deletes* `alias::` — used by the CLI
//!   [`merge`](crate::merge), which concatenates into a fresh source and
//!   re-parses (offsets don't need to be preserved).
//! - [`blank_qualifiers`] *replaces* `alias::` with spaces (newlines
//!   kept) so every following byte keeps its offset — used by the LSP
//!   [`unit`](crate::unit), which must keep per-file spans aligned with
//!   the original text shown in the editor.
//!
//! Both skip string / char literals and comments so a `config::`
//! appearing inside text is never touched.

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_comment_start(chars: &[char], i: usize) -> bool {
    i + 1 < chars.len() && (chars[i + 1] == '/' || chars[i + 1] == '*')
}

/// Copy a string / char literal (honouring `\` escapes) verbatim into
/// `out`; returns the index just past the closing quote.
fn copy_literal(chars: &[char], mut i: usize, out: &mut String) -> usize {
    let quote = chars[i];
    out.push(quote);
    i += 1;
    while i < chars.len() {
        let d = chars[i];
        out.push(d);
        i += 1;
        if d == '\\' && i < chars.len() {
            out.push(chars[i]);
            i += 1;
        } else if d == quote {
            break;
        }
    }
    i
}

/// Copy a `//` or `/* */` comment verbatim into `out`; returns the index
/// just past it.
fn copy_comment(chars: &[char], mut i: usize, out: &mut String) -> usize {
    let block = chars[i + 1] == '*';
    out.push(chars[i]);
    out.push(chars[i + 1]);
    i += 2;
    while i < chars.len() {
        if block {
            if chars[i] == '*' && i + 1 < chars.len() && chars[i + 1] == '/' {
                out.push('*');
                out.push('/');
                return i + 2;
            }
        } else if chars[i] == '\n' {
            break;
        }
        out.push(chars[i]);
        i += 1;
    }
    i
}

/// Outcome of consuming one identifier: how far to advance, the next
/// `prev_ident` state, and whether the `ident::` qualifier matched a
/// bound alias (so the caller can drop or blank it).
struct IdentScan {
    next: usize,
    prev_ident: bool,
    /// `Some(len)` (in **bytes**, including the trailing `::`) when an
    /// alias qualifier should be removed; `None` when the identifier is
    /// emitted. Bytes, not chars, so `blank_qualifiers` keeps source byte
    /// offsets aligned for a non-ASCII alias (`café::X`).
    drop_len: Option<usize>,
}

/// Scan one identifier at `start`. When it is a bound alias immediately
/// followed by `::`, report `drop_len = ident bytes + 2` and emit nothing;
/// otherwise emit the identifier and report `drop_len = None`.
fn scan_ident(chars: &[char], start: usize, aliases: &[String], out: &mut String) -> IdentScan {
    let mut i = start;
    while i < chars.len() && is_ident_char(chars[i]) {
        i += 1;
    }
    let ident: String = chars[start..i].iter().collect();
    let qualifies = i + 1 < chars.len() && chars[i] == ':' && chars[i + 1] == ':';
    if qualifies && aliases.iter().any(|a| a == &ident) {
        IdentScan {
            next: i + 2,
            prev_ident: false,
            // Byte length of `ident` plus the 2-byte `::`, so the blank
            // fill matches the dropped source region byte-for-byte.
            drop_len: Some(ident.len() + 2),
        }
    } else {
        out.push_str(&ident);
        IdentScan {
            next: i,
            prev_ident: true,
            drop_len: None,
        }
    }
}

/// Drive the shared scan, handing matched `alias::` qualifiers to
/// `on_drop` (which either skips them or emits blanks).
fn rewrite(src: &str, aliases: &[String], on_drop: impl Fn(usize, &mut String)) -> String {
    if aliases.is_empty() {
        return src.to_string();
    }
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    let mut prev_ident = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            i = copy_literal(&chars, i, &mut out);
            prev_ident = false;
        } else if c == '/' && is_comment_start(&chars, i) {
            i = copy_comment(&chars, i, &mut out);
            prev_ident = false;
        } else if !prev_ident && (c.is_alphabetic() || c == '_') {
            let scan = scan_ident(&chars, i, aliases, &mut out);
            if let Some(len) = scan.drop_len {
                on_drop(len, &mut out);
            }
            i = scan.next;
            prev_ident = scan.prev_ident;
        } else {
            out.push(c);
            prev_ident = is_ident_char(c);
            i += 1;
        }
    }
    out
}

/// Strip module-alias qualifiers (`config::WIDTH` → `WIDTH`). Used by the
/// CLI merge, which doesn't need to preserve byte offsets.
pub(crate) fn strip_qualifiers(src: &str, aliases: &[String]) -> String {
    rewrite(src, aliases, |_len, _out| {})
}

/// Replace module-alias qualifiers with spaces (`config::WIDTH` →
/// `       WIDTH`). Offsets and line breaks are preserved so spans stay
/// aligned with the original text. The qualifier is single-line, so the
/// blank is plain spaces.
pub(crate) fn blank_qualifiers(src: &str, aliases: &[String]) -> String {
    rewrite(src, aliases, |len, out| {
        for _ in 0..len {
            out.push(' ');
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{blank_qualifiers, strip_qualifiers};

    #[test]
    fn test_strip_qualifiers_rewrites_alias_path() {
        let a = vec!["config".to_string()];
        assert_eq!(
            strip_qualifiers("return config::WIDTH;", &a),
            "return WIDTH;"
        );
    }

    #[test]
    fn test_strip_qualifiers_keeps_literals_and_comments() {
        let a = vec!["config".to_string()];
        assert_eq!(strip_qualifiers("\"config::X\"", &a), "\"config::X\"");
        assert_eq!(strip_qualifiers("// config::X", &a), "// config::X");
    }

    #[test]
    fn test_strip_qualifiers_leaves_unbound_alias() {
        assert_eq!(strip_qualifiers("config::X", &[]), "config::X");
        let a = vec!["other".to_string()];
        assert_eq!(strip_qualifiers("config::X", &a), "config::X");
    }

    #[test]
    fn test_blank_qualifiers_preserves_length_and_offsets() {
        let a = vec!["config".to_string()];
        let src = "return config::WIDTH;";
        let out = blank_qualifiers(src, &a);
        // Same byte length; `config::` (8 bytes) became 8 spaces, so the
        // `WIDTH` token keeps its original offset.
        assert_eq!(out.len(), src.len());
        assert_eq!(out, "return         WIDTH;");
        assert_eq!(src.find("WIDTH"), out.find("WIDTH"));
    }

    #[test]
    fn test_blank_qualifiers_keeps_strings() {
        let a = vec!["config".to_string()];
        assert_eq!(blank_qualifiers("\"config::X\"", &a), "\"config::X\"");
    }

    #[test]
    fn test_blank_qualifiers_non_ascii_alias_preserves_byte_offsets() {
        // `café` is 4 chars but 5 bytes; `café::` is therefore 7 bytes. The
        // blank fill must be byte-accurate so the trailing token keeps its
        // original byte offset (the LSP "offsets preserved" invariant).
        let a = vec!["café".to_string()];
        let src = "return café::WIDTH;";
        let out = blank_qualifiers(src, &a);
        assert_eq!(out.len(), src.len());
        assert_eq!(src.find("WIDTH"), out.find("WIDTH"));
    }
}
