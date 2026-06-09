//! Module-alias qualifier stripping for the project merge.
//!
//! When a file binds a module alias (`use crate::config;`), its
//! `config::X` reads must become bare `X` in the merged single-namespace
//! unit. This rewrites the source textually, skipping string / char
//! literals and comments so a `config::` appearing inside text is never
//! touched — only real `alias::` tokens at an identifier boundary are
//! removed. Entry/exit: pure `&str` → `String`, no I/O.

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

/// Scan one identifier starting at `start`. If it is a bound alias
/// immediately followed by `::`, drop `alias::` and return
/// `(index past "::", false)`. Otherwise emit the identifier and return
/// `(index past it, true)`. The bool is the next `prev_ident` state.
fn scan_ident(chars: &[char], start: usize, aliases: &[String], out: &mut String) -> (usize, bool) {
    let mut i = start;
    while i < chars.len() && is_ident_char(chars[i]) {
        i += 1;
    }
    let ident: String = chars[start..i].iter().collect();
    let qualifies = i + 1 < chars.len() && chars[i] == ':' && chars[i + 1] == ':';
    if qualifies && aliases.iter().any(|a| a == &ident) {
        (i + 2, false)
    } else {
        out.push_str(&ident);
        (i, true)
    }
}

/// Strip module-alias qualifiers (`config::WIDTH` → `WIDTH`) for each
/// alias the file bound via a module import. Literals and comments are
/// passed through untouched; only `alias::` at an identifier boundary is
/// removed.
pub(super) fn strip_qualifiers(src: &str, aliases: &[String]) -> String {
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
            let (next, kept) = scan_ident(&chars, i, aliases, &mut out);
            i = next;
            prev_ident = kept;
        } else {
            out.push(c);
            prev_ident = is_ident_char(c);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::strip_qualifiers;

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
        // `config::` inside a string and a comment must survive verbatim.
        assert_eq!(strip_qualifiers("\"config::X\"", &a), "\"config::X\"");
        assert_eq!(strip_qualifiers("// config::X", &a), "// config::X");
    }

    #[test]
    fn test_strip_qualifiers_leaves_unbound_alias() {
        // No bound aliases → source returned unchanged.
        assert_eq!(strip_qualifiers("config::X", &[]), "config::X");
        // A different alias is not stripped.
        let a = vec!["other".to_string()];
        assert_eq!(strip_qualifiers("config::X", &a), "config::X");
    }
}
