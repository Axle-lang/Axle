//! Small render helpers: signature splitting + inline-Markdown / HTML
//! utilities shared by the JSON emitter.

/// Pieces extracted from a raw signature string so the JSON emitter can
/// expose the bare name, return type and a plain-text signature.
pub(super) struct SignatureParts<'a> {
    native: bool,
    method: &'a str,
    ret_ty: &'a str,
    error_set: &'a str,
    name: String,
}

impl<'a> SignatureParts<'a> {
    pub(super) fn parse(sig: &'a str, native: bool) -> Self {
        let body = sig.strip_prefix("fn ").unwrap_or(sig);
        // The failure component of the return type is written `R ! E1, E2`;
        // ` ! ` (spaced) is the error-set marker — it never collides with
        // `!=` or prefix negation, which carry no surrounding spaces.
        let (head, error_set) = match body.find(" ! ") {
            Some(at) => (&body[..at], &body[at + " ! ".len()..]),
            None => (body, ""),
        };
        let split = match head.find(')') {
            Some(rparen) => head[rparen..].find(':').map(|c| rparen + c),
            None => None,
        };
        let (method, ret_ty) = match split {
            Some(at) => (head[..at].trim_end(), head[at + 1..].trim()),
            None => (head.trim(), ""),
        };
        let name = method.split('(').next().unwrap_or("").trim().to_string();
        Self {
            native,
            method,
            ret_ty,
            error_set,
            name,
        }
    }

    /// Return type without the leading `:` (empty when none).
    pub(super) fn ret_ty(&self) -> &str {
        self.ret_ty
    }

    /// Bare member name (`get`), no parameters or types.
    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Whether the member is an `extern "C"` (FFI) declaration.
    pub(super) fn native(&self) -> bool {
        self.native
    }

    /// Plain-text signature for the JSON model:
    /// `set(index : i32, value : T) : T ! IndexOutOfBoundsException`.
    pub(super) fn plain_sig(&self) -> String {
        let mut s = self.method.to_string();
        if !self.ret_ty.is_empty() {
            s.push_str(" : ");
            s.push_str(self.ret_ty);
        }
        if !self.error_set.is_empty() {
            s.push_str(" ! ");
            s.push_str(self.error_set.trim());
        }
        s
    }
}

/// Render inline Markdown to HTML: `` `code` `` spans become `<code>`,
/// everything else is HTML-escaped. Block constructs are intentionally
/// left untouched — the consumer drops this into a `<p>` / `<span>`
/// where only inline HTML is valid, and any newlines are preserved by
/// the caller's CSS. The Svelte site renders the field with `{@html}`,
/// never re-parsing Markdown in JS; without this the backticks show
/// through literally.
pub(super) fn inline_md_html(s: &str) -> String {
    let mut out = String::new();
    let mut buf = String::new();
    let mut in_code = false;
    for ch in s.chars() {
        if ch == '`' {
            out.push_str(&html_escape(&buf));
            buf.clear();
            out.push_str(if in_code { "</code>" } else { "<code>" });
            in_code = !in_code;
        } else {
            buf.push(ch);
        }
    }
    out.push_str(&html_escape(&buf));
    if in_code {
        out.push_str("</code>");
    }
    out
}

/// Minimal HTML escape for the four characters that break a cell /
/// attribute. Doesn't try to handle the full HTML5 entity set.
pub(super) fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}
