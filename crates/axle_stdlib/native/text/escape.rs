//! `std/escape` — context-specific string escapers.

use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;

#[axle_native]
fn __axle_stdlib_escape_htmlEscape(s: AxleString) -> AxleString {
    let mut out = String::with_capacity(s.as_str().len());
    for c in s.as_str().chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_escape_htmlAttrEscape(s: AxleString) -> AxleString {
    // Same as htmlEscape — covering both quote styles is the
    // safe default; callers that have already chosen the quote
    // style can use this without surprises.
    __axle_stdlib_escape_htmlEscape(s)
}

fn decode_numeric_entity(body: &str) -> Option<char> {
    let (radix, num) = if let Some(rest) = body.strip_prefix('x').or_else(|| body.strip_prefix('X'))
    {
        (16, rest)
    } else {
        (10, body)
    };
    let code = u32::from_str_radix(num, radix).ok()?;
    char::from_u32(code)
}

#[axle_native]
fn __axle_stdlib_escape_htmlUnescape(s: AxleString) -> AxleString {
    let view = s.as_str();
    let mut out = String::with_capacity(view.len());
    let bytes = view.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'&' {
            // Fast path: copy until next `&`.
            let next = bytes[i..]
                .iter()
                .position(|&b| b == b'&')
                .map(|p| i + p)
                .unwrap_or(bytes.len());
            out.push_str(&view[i..next]);
            i = next;
            continue;
        }
        let Some(end_rel) = view[i..].find(';') else {
            out.push_str(&view[i..]);
            break;
        };
        let end = i + end_rel;
        let body = &view[i + 1..end];
        match body {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" | "#39" => out.push('\''),
            _ if body.starts_with('#') => {
                if let Some(c) = decode_numeric_entity(&body[1..]) {
                    out.push(c);
                } else {
                    out.push_str(&view[i..=end]);
                }
            }
            _ => out.push_str(&view[i..=end]),
        }
        i = end + 1;
    }
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_escape_shellQuotePosix(s: AxleString) -> AxleString {
    // Wrap in single quotes; escape inner `'` as `'\''`.
    let view = s.as_str();
    let mut out = String::with_capacity(view.len() + 2);
    out.push('\'');
    for c in view.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_escape_shellQuoteWindows(s: AxleString) -> AxleString {
    // cmd.exe rules: double quote, escape inner `"` as `""`,
    // escape `\` only when followed by a `"`. Conservative form
    // here that handles the common case (no embedded `\`-runs).
    let view = s.as_str();
    let mut out = String::with_capacity(view.len() + 2);
    out.push('"');
    for c in view.chars() {
        if c == '"' {
            out.push_str("\"\"");
        } else {
            out.push(c);
        }
    }
    out.push('"');
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_escape_sqlEscapeLiteral(s: AxleString) -> AxleString {
    AxleString::from_rust(s.as_str().replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn html_escape_basic() {
        let r = __axle_stdlib_escape_htmlEscape(s("a < b & c > d"));
        assert_eq!(r.as_str(), "a &lt; b &amp; c &gt; d");
    }

    #[test]
    fn html_escape_quotes() {
        let r = __axle_stdlib_escape_htmlEscape(s(r#"he said "hi" / 'bye'"#));
        assert_eq!(r.as_str(), r#"he said &quot;hi&quot; / &#39;bye&#39;"#);
    }

    #[test]
    fn html_unescape_round_trip() {
        let original = "Tom & Jerry <3 \"foo\" 'bar'";
        let escaped = __axle_stdlib_escape_htmlEscape(s(original));
        let back = __axle_stdlib_escape_htmlUnescape(s(escaped.as_str()));
        assert_eq!(back.as_str(), original);
    }

    #[test]
    fn html_unescape_numeric_entity() {
        assert_eq!(
            __axle_stdlib_escape_htmlUnescape(s("&#65;&#x42;")).as_str(),
            "AB"
        );
    }

    #[test]
    fn shell_posix_escapes_single_quote() {
        let r = __axle_stdlib_escape_shellQuotePosix(s("it's"));
        assert_eq!(r.as_str(), r#"'it'\''s'"#);
    }

    #[test]
    fn sql_literal_doubles_quote() {
        let r = __axle_stdlib_escape_sqlEscapeLiteral(s("O'Brien"));
        assert_eq!(r.as_str(), "O''Brien");
    }
}
